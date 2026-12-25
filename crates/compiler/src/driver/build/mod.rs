//! The generated Cargo project, and building it.
//!
//! For a program `dir/foo.ouro` the project lives in
//! `dir/.ouro/build/foo_<hash>/`, and its package (and binary) is
//! `ouro_foo_<hash>`, where the hash is of the program's canonical path. So
//! every program has its own project and binary, even when names differ only
//! in case (`Foo.ouro`, `foo.ouro`) or sanitize to the same stem
//! (`a-b.ouro`, `a_b.ouro`), and concurrent builds never share one. The
//! project depends on the runtime crate (and a program with macro code on
//! the syntax crate) by path and builds into one shared
//! target directory: `$OURO_TARGET_DIR`, or `~/repos/ouro-target` when that
//! is unset.
//!
//! Files are only rewritten when their contents change, so an unchanged
//! program is not rebuilt.
//!
//! If the build fails, that is a bug in Ouro, never in the user's program:
//! the build output goes to a log file and the user sees only
//! [`BuildError::Ice`]'s message.

pub mod probe;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where a workspace crate (`runtime`, `syntax`) is. Baked in when the
/// compiler is built; fine while Ouro is run from a checkout.
fn crate_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name);
    std::path::absolute(&dir).unwrap_or(dir)
}

/// The shared target directory for every generated program.
pub fn target_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("OURO_TARGET_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(home) => Path::new(&home).join("repos/ouro-target"),
        None => PathBuf::from(".ouro/target"),
    }
}

/// The generated project directory for the program at `source`.
pub fn build_dir(source: &Path) -> PathBuf {
    let parent = source.parent().unwrap_or(Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    parent.join(".ouro/build").join(program_id(source))
}

/// `<readable stem>_<hash of the canonical path>`: unique to the program.
fn program_id(source: &Path) -> String {
    let canonical = std::fs::canonicalize(source)
        .or_else(|_| std::path::absolute(source))
        .unwrap_or_else(|_| source.to_path_buf());
    format!(
        "{}_{:016x}",
        sanitize(&stem(source)),
        fnv1a(canonical.to_string_lossy().as_bytes())
    )
}

fn stem(source: &Path) -> String {
    source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main".into())
}

/// `[a-z0-9_]` only, never empty, never starting with a digit.
fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'p');
    }
    out
}

/// A Cargo package (and binary) name unique to the program at `source`:
/// `ouro_<stem>_<hash of the canonical path>`.
pub fn package_name(source: &Path) -> String {
    format!("ouro_{}", program_id(source))
}

/// FNV-1a: stable across compiler builds, unlike `DefaultHasher`.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The runtime features the generated program needs: `sqlite` and `postgres`
/// for the drivers (they build rusqlite, the postgres crate), `orm` for the rest of the database runtime.
fn runtime_features(rust_src: &str) -> Vec<&'static str> {
    const ORM_PATHS: [&str; 6] = [
        "ouro_rt::orm::",
        "ouro_rt::sql::",
        "ouro_rt::rust::Connection",
        "ouro_rt::rust::Session",
        "ouro_rt::rust::Row",
        "ouro_rt::rust::Value",
    ];
    let drivers = [
        ("sqlite", "ouro_rt::sqlite::"),
        ("postgres", "ouro_rt::postgres::"),
    ];
    let used: Vec<&'static str> = drivers
        .iter()
        .filter(|(_, path)| rust_src.contains(path))
        .map(|(feature, _)| *feature)
        .collect();
    if !used.is_empty() {
        used
    } else if ORM_PATHS.iter().any(|p| rust_src.contains(p)) {
        vec!["orm"]
    } else {
        vec![]
    }
}

/// Whether the generated program has macro code (it is a macro library, or
/// imports a module with macros), which needs the syntax tree and the macro
/// protocol.
fn uses_syntax(rust_src: &str) -> bool {
    rust_src.contains("ouro_syntax::")
}

fn manifest(package: &str, features: &[&str], syntax: bool) -> String {
    let features = if features.is_empty() {
        String::new()
    } else {
        format!(", features = {features:?}")
    };
    let runtime = crate_dir("runtime");
    let syntax = if syntax {
        format!("ouro_syntax = {{ path = {:?} }}\n", crate_dir("syntax"))
    } else {
        String::new()
    };
    // `{:?}` gives a quoted string with TOML-compatible escapes for paths.
    format!(
        r#"# Generated by the Ouro compiler. Do not edit.
[package]
name = "{package}"
version = "0.0.0"
edition = "2021"
publish = false

[dependencies]
ouro_rt = {{ path = {runtime:?}{features} }}
{syntax}
[profile.dev]
panic = "abort"
overflow-checks = false
debug = "line-tables-only"

[profile.release]
panic = "abort"
overflow-checks = false

# Not part of any enclosing workspace.
[workspace]
"#
    )
}

/// Why a build failed.
#[derive(Debug)]
pub enum BuildError {
    /// The generated code did not build. The build output is in `log`.
    Ice { log: PathBuf },
    /// The build tool could not be started, or a file couldn't be written.
    Setup(String),
}

pub const ICE_MESSAGE: &str = "internal compiler error: generated code failed to build. This is a bug in Ouro, not in your program.";

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::Ice { log } => write!(
                f,
                "{ICE_MESSAGE}\nThe details are in {}; please include that file in a bug report.",
                log.display()
            ),
            BuildError::Setup(msg) => write!(f, "error: {msg}"),
        }
    }
}

/// Write `path` only if its contents differ, so Cargo's cache stays warm.
fn write_if_changed(path: &Path, contents: &str) -> Result<(), BuildError> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == contents) {
        return Ok(());
    }
    std::fs::write(path, contents)
        .map_err(|e| BuildError::Setup(format!("can't write `{}`: {e}", path.display())))
}

/// How much cargo optimizes: `Dev` rebuilds fast, `Release` runs fast.
#[derive(Clone, Copy)]
pub enum Profile {
    Dev,
    Release,
}

/// Write the project for `rust_src` into `dir` and build it with cargo.
/// Returns the path of the binary.
pub fn build(
    rust_src: &str,
    dir: &Path,
    package: &str,
    profile: Profile,
) -> Result<PathBuf, BuildError> {
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir)
        .map_err(|e| BuildError::Setup(format!("can't create `{}`: {e}", src_dir.display())))?;
    // Keep generated projects out of version control: `.ouro/.gitignore`.
    if let Some(ouro_dir) = dir.ancestors().find(|a| a.ends_with(".ouro")) {
        write_if_changed(&ouro_dir.join(".gitignore"), "*\n")?;
    }
    write_if_changed(
        &dir.join("Cargo.toml"),
        &manifest(package, &runtime_features(rust_src), uses_syntax(rust_src)),
    )?;
    write_if_changed(&src_dir.join("main.rs"), rust_src)?;

    let target = target_dir();
    let log = dir.join("build.log");
    let (flags, out_dir): (&[&str], &str) = match profile {
        Profile::Dev => (&[], "debug"),
        Profile::Release => (&["--release"], "release"),
    };
    let out = Command::new("cargo")
        .arg("build")
        .args(flags)
        .args(["--quiet", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target)
        .env_remove("RUSTFLAGS")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            BuildError::Setup(format!(
                "can't start the build tool needed to run programs: {e}"
            ))
        })?;
    if !out.status.success() {
        let mut text = format!("cargo build failed: {}\n\n", out.status);
        text.push_str(&String::from_utf8_lossy(&out.stdout));
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        let _ = std::fs::write(&log, text);
        return Err(BuildError::Ice { log });
    }
    let _ = std::fs::remove_file(&log);
    let exe = format!("{package}{}", std::env::consts::EXE_SUFFIX);
    Ok(target.join(out_dir).join(exe))
}

#[cfg(test)]
mod tests;
