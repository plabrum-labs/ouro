//! Fixture tests through the real `ouro` binary.
//!
//! - `tests/fixtures/pass/NAME.ouro`: `ouro check` must exit 0 with no output.
//!   It must also run with `ouro run`, exit 0, print nothing on stderr,
//!   and print exactly `NAME.stdout`.
//! - `tests/fixtures/fail/NAME.ouro`: `ouro check` must exit 1, and its
//!   stderr must equal `NAME.stderr`. A fixture named `run_*` is instead
//!   run with `ouro run` (for errors only `run` reports, such as a missing
//!   `main`).
//! - `tests/fixtures/warn/NAME.ouro`: `ouro check` must exit 0 (warnings
//!   don't fail the build), and its stderr must equal `NAME.stderr`.
//! - `tests/fixtures/trap/NAME.ouro`: `ouro run` must exit with status 101
//!   (a runtime error), and its stderr must equal `NAME.stderr`. A fixture
//!   whose name contains `out_of_memory` is built with `ouro build` instead,
//!   and the program runs with its address space limited to
//!   [`OOM_LIMIT_KB`], so it runs out of memory quickly and harmlessly.
//!
//! The binary runs with the repository root as its working directory, so
//! paths in diagnostics are relative to the root.
//!
//! `UPDATE_SNAPSHOTS=1 cargo test` rewrites the `.stdout` and `.stderr`
//! snapshots.
//!
//! Programs build into the shared target directory (`OURO_TARGET_DIR`, or
//! `~/repos/ouro-target`); fixtures run on several threads at once.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn updating() -> bool {
    std::env::var_os("UPDATE_SNAPSHOTS").is_some_and(|v| v != "0" && !v.is_empty())
}

/// The folder under `tests/fixtures/` to run from: `OURO_FIXTURES=<construct>`
/// (empty or unset means all of it).
fn fixtures_base() -> String {
    match std::env::var("OURO_FIXTURES") {
        Ok(c) if !c.is_empty() => format!("tests/fixtures/{c}"),
        _ => "tests/fixtures".to_string(),
    }
}

/// True when `OURO_FIXTURES` narrows the run (a construct may have no fixtures
/// of some kinds).
fn filtered() -> bool {
    std::env::var("OURO_FIXTURES").is_ok_and(|c| !c.is_empty())
}

/// Fixture paths (relative to the repo root) of one `kind` (`pass`, `fail`,
/// `trap` or `warn`): every fixture in a directory named `kind` anywhere
/// under `tests/fixtures/` (or under `OURO_FIXTURES`). Works for the flat
/// `fixtures/<kind>/` layout and for `fixtures/<construct>/<kind>/`. Each is
/// a `NAME.ouro`, or a directory `NAME` holding a `main.ouro` (a multi-file
/// program).
fn fixtures(kind: &str) -> Vec<String> {
    let base = fixtures_base();
    let mut out = Vec::new();
    if base.rsplit('/').next() == Some(kind) {
        // The filter names a kind folder itself (flat layout: `pass`).
        collect_dir(&base, &mut out);
    } else {
        collect_kind(&base, kind, &mut out);
    }
    out.sort();
    out
}

/// Add the fixtures directly inside `dir` to `out`.
fn collect_dir(dir: &str, out: &mut Vec<String>) {
    let inner = std::fs::read_dir(repo_root().join(dir)).unwrap();
    for f in inner.map(|f| f.unwrap()) {
        let fname = f.file_name().into_string().unwrap();
        if !fname.starts_with('.')
            && (fname.ends_with(".ouro") || f.path().join("main.ouro").is_file())
        {
            out.push(format!("{dir}/{fname}"));
        }
    }
}

fn collect_kind(dir: &str, kind: &str, out: &mut Vec<String>) {
    let root = repo_root();
    let entries =
        std::fs::read_dir(root.join(dir)).unwrap_or_else(|e| panic!("can't read {dir}: {e}"));
    for e in entries.map(|e| e.unwrap()) {
        let n = e.file_name().into_string().unwrap();
        if n.starts_with('.') || !e.path().is_dir() {
            continue;
        }
        let sub = format!("{dir}/{n}");
        if n == kind {
            collect_dir(&sub, out);
        } else {
            collect_kind(&sub, kind, out);
        }
    }
}

fn ouro(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(args)
        .current_dir(repo_root())
        .env("OURO_TARGET_DIR", target_dir())
        .env("OURO_TEST_LIBRARY", "1")
        .output()
        .expect("failed to run ouro")
}

/// Shared target directory for generated programs.
fn target_dir() -> String {
    std::env::var("OURO_TARGET_DIR").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/repos/ouro-target")
    })
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn check_pass(fixture: &str, failures: &mut Vec<String>) {
    let out = ouro(&["check", fixture]);
    if !out.status.success() || !out.stdout.is_empty() || !out.stderr.is_empty() {
        failures.push(format!(
            "{fixture}: `ouro check` should succeed silently, got {}\nstdout:\n{}\nstderr:\n{}",
            out.status,
            text(&out.stdout),
            text(&out.stderr)
        ));
    }
}

/// `NAME.ouro` -> `NAME<ext>`; a fixture directory `NAME` -> `NAME<ext>`
/// next to it.
fn snapshot_name(fixture: &str, ext: &str) -> String {
    match fixture.strip_suffix(".ouro") {
        Some(stem) => format!("{stem}{ext}"),
        None => format!("{fixture}{ext}"),
    }
}

/// Compare `actual` with the snapshot file, or rewrite it when updating.
fn snapshot(fixture: &str, ext: &str, actual: &str, failures: &mut Vec<String>) {
    let path = repo_root().join(snapshot_name(fixture, ext));
    if updating() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    match std::fs::read_to_string(&path) {
        Ok(expected) if expected == actual => {}
        Ok(expected) => failures.push(format!(
            "{fixture}: output differs from {}\n--- expected\n{expected}--- actual\n{actual}",
            path.display()
        )),
        Err(_) => failures.push(format!(
            "{fixture}: missing snapshot {} (run with UPDATE_SNAPSHOTS=1)\n--- actual\n{actual}",
            path.display()
        )),
    }
}

fn run_pass(fixture: &str, failures: &mut Vec<String>) {
    let out = ouro(&["run", fixture]);
    if !out.status.success() || !out.stderr.is_empty() {
        failures.push(format!(
            "{fixture}: `ouro run` should succeed with no stderr, got {}\nstderr:\n{}",
            out.status,
            text(&out.stderr)
        ));
    }
    snapshot(fixture, ".stdout", &text(&out.stdout), failures);
}

fn check_fail(fixture: &str, failures: &mut Vec<String>) {
    let name = fixture.rsplit('/').next().unwrap();
    let cmd = if name.starts_with("run_") {
        "run"
    } else {
        "check"
    };
    let out = ouro(&[cmd, fixture]);
    if out.status.code() != Some(1) {
        failures.push(format!(
            "{fixture}: expected exit code 1, got {}",
            out.status
        ));
    }
    if !out.stdout.is_empty() {
        failures.push(format!(
            "{fixture}: unexpected stdout:\n{}",
            text(&out.stdout)
        ));
    }
    snapshot(fixture, ".stderr", &text(&out.stderr), failures);
}

fn check_warn(fixture: &str, failures: &mut Vec<String>) {
    let out = ouro(&["check", fixture]);
    if out.status.code() != Some(0) {
        failures.push(format!(
            "{fixture}: warnings must not fail `ouro check`, got {}",
            out.status
        ));
    }
    if !out.stdout.is_empty() {
        failures.push(format!(
            "{fixture}: unexpected stdout:\n{}",
            text(&out.stdout)
        ));
    }
    let stderr = text(&out.stderr);
    if !stderr.starts_with("warning: ") || stderr.contains("\nerror") {
        failures.push(format!("{fixture}: expected only warnings, got:\n{stderr}"));
    }
    snapshot(fixture, ".stderr", &stderr, failures);
}

/// The address-space limit for `out_of_memory` trap fixtures: room for the
/// program's large main stack, and not much more.
const OOM_LIMIT_KB: u64 = 2 << 20;

/// Build `fixture` and run it with its memory limited (see the module docs).
fn run_with_memory_limit(fixture: &str) -> Output {
    let name = fixture.rsplit('/').next().unwrap().replace(".ouro", "");
    let dir = std::env::temp_dir().join(format!("ouro-oom-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(&name);
    let built = ouro(&["build", fixture, "-o", exe.to_str().unwrap()]);
    assert!(built.status.success(), "{}", text(&built.stderr));
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!("ulimit -v {OOM_LIMIT_KB} && exec \"$0\""))
        .arg(&exe)
        .output()
        .expect("failed to run sh");
    let _ = std::fs::remove_dir_all(&dir);
    out
}

fn run_trap(fixture: &str, failures: &mut Vec<String>) {
    let out = if fixture.contains("out_of_memory") {
        run_with_memory_limit(fixture)
    } else {
        ouro(&["run", fixture])
    };
    if out.status.code() != Some(101) {
        failures.push(format!(
            "{fixture}: expected exit code 101, got {}\nstderr:\n{}",
            out.status,
            text(&out.stderr)
        ));
    }
    snapshot(fixture, ".stderr", &text(&out.stderr), failures);
}

/// Run `f` on every fixture, on a few threads.
fn each(all: &[String], f: fn(&str, &mut Vec<String>)) -> Vec<String> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(fixture) = all.get(i) else { break };
                let mut mine = Vec::new();
                f(fixture, &mut mine);
                failures.lock().unwrap().extend(mine);
            });
        }
    });
    failures.into_inner().unwrap()
}

#[test]
fn fixtures_pass() {
    let mut failures = Vec::new();
    let all = fixtures("pass");
    assert!(!all.is_empty() || filtered());
    for f in &all {
        check_pass(f, &mut failures);
    }
    failures.extend(each(&all, run_pass));
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn fixtures_trap() {
    let all = fixtures("trap");
    assert!(!all.is_empty() || filtered());
    let failures = each(&all, run_trap);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn fixtures_fail() {
    let all = fixtures("fail");
    assert!(!all.is_empty() || filtered());
    let failures = each(&all, check_fail);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn fixtures_warn() {
    let all = fixtures("warn");
    assert!(!all.is_empty() || filtered());
    let failures = each(&all, check_warn);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// `ouro run` prints warnings to stderr, exactly as `ouro check` does, and
/// still builds and runs the program.
#[test]
fn run_prints_warnings_then_runs() {
    let fixture = "tests/fixtures/functions/warn/unused_local.ouro";
    let out = ouro(&["run", fixture]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "12\n");
    let expected =
        std::fs::read_to_string(repo_root().join(snapshot_name(fixture, ".stderr"))).unwrap();
    assert_eq!(text(&out.stderr), expected);
}

/// A scratch directory holding copies of fixtures, named `names` (as
/// `(fixture path, new file name)`).
fn scratch_project(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ouro-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (from, to) in files {
        std::fs::copy(repo_root().join(from), dir.join(to)).unwrap();
    }
    dir
}

#[test]
fn check_directory_of_passing_files_is_silent() {
    let dir = scratch_project(
        "check-pass",
        &[
            ("tests/fixtures/strings/pass/str_len.ouro", "a.ouro"),
            ("tests/fixtures/functions/pass/recursion_fib.ouro", "b.ouro"),
        ],
    );
    let out = ouro(&["check", dir.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        out.stdout.is_empty() && out.stderr.is_empty(),
        "{}",
        text(&out.stderr)
    );
}

/// A directory is one project: every file in it is checked, and the errors
/// come out file by file, in path order.
#[test]
fn check_directory_reports_every_file_in_order() {
    let names = [
        "functions/fail/unknown_name",
        "operators/fail/int_float_mix",
        "operators/fail/float_eq",
    ];
    let files: Vec<(String, String)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (format!("tests/fixtures/{n}.ouro"), format!("f{i}.ouro")))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = scratch_project("check-fail", &refs);
    let out = ouro(&["check", dir.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(1));
    let mut expected = String::new();
    for (from, to) in &files {
        let snap = repo_root().join(from.replace(".ouro", ".stderr"));
        let shown = dir.join(to).display().to_string();
        expected += &std::fs::read_to_string(snap)
            .unwrap()
            .replace(from.as_str(), &shown);
    }
    assert_eq!(text(&out.stderr), expected);
}

#[test]
fn lsp_with_arguments_is_a_usage_error() {
    let out = ouro(&["lsp", "tests/fixtures/strings/pass"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("takes no arguments"));
}

#[test]
fn run_prints_only_program_output() {
    // Run a private copy: the pass-fixture runner builds the original
    // concurrently, and both would share its `.ouro` build directory.
    let dir = std::env::temp_dir().join(format!("ouro-run-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("recursion_fib.ouro");
    std::fs::copy(
        repo_root().join("tests/fixtures/functions/pass/recursion_fib.ouro"),
        &src,
    )
    .unwrap();
    let out = ouro(&["run", src.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "0 1 1 55 75025\n100000\n");
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
}

#[test]
fn build_writes_a_binary() {
    let dir = std::env::temp_dir().join(format!("ouro-build-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("fib");
    let out = ouro(&[
        "build",
        "tests/fixtures/functions/pass/recursion_fib.ouro",
        "-o",
        exe.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    let run = Command::new(&exe).output().unwrap();
    assert_eq!(text(&run.stdout), "0 1 1 55 75025\n100000\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compile_errors_stop_before_codegen() {
    let out = ouro(&["run", "tests/fixtures/functions/fail/unknown_name.ouro"]);
    assert_eq!(out.status.code(), Some(1));
    let expected = std::fs::read_to_string(
        repo_root().join("tests/fixtures/functions/fail/unknown_name.stderr"),
    )
    .unwrap();
    assert_eq!(text(&out.stderr), expected);
}
