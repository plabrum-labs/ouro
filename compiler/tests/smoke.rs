//! The smoke test: every program in `examples/` goes through every tool.
//! It catches regressions; correctness lives in unit tests. See `compiler/tests/CLAUDE.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .into()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn ouro(args: &[&str]) -> Output {
    let target = std::env::var("OURO_TARGET_DIR")
        .unwrap_or_else(|_| format!("{}/repos/ouro-target", std::env::var("HOME").unwrap()));
    Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(args)
        .current_dir(root())
        .env("OURO_TARGET_DIR", target)
        .output()
        .unwrap()
}

fn sorted(dir: &Path, keep: impl Fn(&Path) -> bool) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| keep(p))
        .map(|p| p.strip_prefix(root()).unwrap().display().to_string())
        .collect();
    out.sort();
    out
}

fn examples() -> Vec<String> {
    sorted(&root().join("examples"), |p| p.is_dir())
}

fn sources(dir: &str) -> Vec<String> {
    sorted(&root().join(dir), |p| {
        p.extension().is_some_and(|e| e == "ouro")
    })
}

/// `ouro check` is silent, `ouro fmt --check` passes, and `ouro run` prints
/// `expected.stdout` (`UPDATE_SNAPSHOTS=1` rewrites it: review the diff).
fn cli(dir: &str) -> Vec<String> {
    let mut failures = Vec::new();
    for args in [&["check", dir][..], &["fmt", "--check", dir]] {
        let out = ouro(args);
        if !out.status.success() || !out.stdout.is_empty() || !out.stderr.is_empty() {
            failures.push(format!(
                "`ouro {}`: {}\n{}{}",
                args.join(" "),
                out.status,
                text(&out.stdout),
                text(&out.stderr)
            ));
        }
    }
    let out = ouro(&["run", &format!("{dir}/main.ouro")]);
    let got = text(&out.stdout);
    let expected_path = root().join(dir).join("expected.stdout");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&expected_path, &got).unwrap();
    }
    let expected = std::fs::read_to_string(&expected_path).unwrap_or_default();
    if !out.status.success() || !out.stderr.is_empty() || got != expected {
        failures.push(format!(
            "`ouro run {dir}/main.ouro`: {}\n{}--- expected\n{expected}--- got\n{got}",
            out.status,
            text(&out.stderr)
        ));
    }
    failures
}

/// The language server, in process, publishes no diagnostics for any file.
fn lsp(dir: &str) -> Vec<String> {
    let frame = |v: serde_json::Value| {
        let body = v.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };
    let mut input =
        frame(serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}));
    input += &frame(serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    for file in sources(dir) {
        let path = root().join(&file);
        input += &frame(serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {"textDocument": {
                "uri": format!("file://{}", path.display()),
                "languageId": "ouro",
                "version": 1,
                "text": std::fs::read_to_string(&path).unwrap(),
            }},
        }));
    }
    input += &frame(serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}));
    input += &frame(serde_json::json!({"jsonrpc": "2.0", "method": "exit"}));
    let mut output = Vec::new();
    let code = ouro::lsp::serve(&mut input.as_bytes(), &mut output);
    let output = text(&output);
    let mut failures: Vec<String> = output
        .split("Content-Length: ")
        .filter_map(|m| m.split_once("\r\n\r\n"))
        .map(|(_, body)| serde_json::from_str::<serde_json::Value>(body).unwrap())
        .filter(|m| {
            m["method"] == "textDocument/publishDiagnostics"
                && m["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(|d| !d.is_empty())
                || m.get("error").is_some()
        })
        .map(|m| format!("lsp: {m}"))
        .collect();
    if code != 0 {
        failures.push(format!("lsp: exit code {code}"));
    }
    failures
}

/// The tree-sitter grammar parses every file with no ERROR or MISSING node.
/// Needs the `tree-sitter` CLI and `cc`; `OURO_SKIP_TREE_SITTER=1` skips it.
fn tree_sitter(files: &[String]) -> Vec<String> {
    if std::env::var_os("OURO_SKIP_TREE_SITTER").is_some() {
        return Vec::new();
    }
    let grammar = root().join("editors/tree-sitter-ouro");
    let built = Command::new("make").current_dir(&grammar).output().unwrap();
    assert!(built.status.success(), "{}", text(&built.stderr));
    let config = grammar.join("build/config.json");
    std::fs::write(&config, "{\"parser-directories\": []}\n").unwrap();
    let out = Command::new("tree-sitter")
        .args(["parse", "-q", "--lang-name", "ouro", "--config-path"])
        .arg(&config)
        .arg("-l")
        .arg(grammar.join("build/ouro.so"))
        .args(files)
        .current_dir(root())
        .output()
        .expect("the `tree-sitter` CLI is not installed (OURO_SKIP_TREE_SITTER=1 skips this)");
    if out.status.success() {
        Vec::new()
    } else {
        vec![format!("tree-sitter:\n{}", text(&out.stdout))]
    }
}

#[test]
fn examples_pass_every_tool() {
    let all = examples();
    let mut failures: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = all
            .iter()
            .map(|dir| {
                s.spawn(move || {
                    cli(dir)
                        .into_iter()
                        .chain(lsp(dir))
                        .map(|f| format!("{dir}: {f}"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    let files: Vec<String> = all.iter().flat_map(|d| sources(d)).collect();
    failures.extend(tree_sitter(&files));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
