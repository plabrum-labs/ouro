//! Cross-tool consistency over every program we have (task 048).
//!
//! The same corpus goes through each tool and they must agree:
//!
//! - **fmt:** idempotent on every guide block (the fixtures and examples are
//!   covered by `fmt.rs`), and a formatted guide block that has an `output`
//!   block still prints exactly that output.
//! - **tree-sitter:** no ERROR/MISSING nodes for `warn` and `trap` fixtures
//!   or guide blocks (`editors.rs` covers `pass` and `examples`), and every
//!   `fail` fixture whose error is a *syntax* error (the parser rejects it,
//!   so `ouro fmt` refuses it) has an ERROR/MISSING node.
//!
//! The LSP truncation sweep lives in `lsp.rs`.

mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::process::Command;

/// (1-based line of the fence, body, expected output) for each ```` ```ouro ```` block.
fn guide_blocks() -> Vec<(usize, String, Option<String>)> {
    let src = std::fs::read_to_string(repo_root().join("docs/guide.md")).unwrap();
    let mut fences: Vec<(String, usize, String)> = Vec::new();
    let mut open: Option<(String, usize, String)> = None;
    for (i, line) in src.lines().enumerate() {
        match &mut open {
            None => {
                if let Some(info) = line.strip_prefix("```") {
                    open = Some((info.trim().to_string(), i + 1, String::new()));
                }
            }
            Some((_, _, body)) => {
                if line.starts_with("```") {
                    fences.push(open.take().unwrap());
                } else {
                    body.push_str(line);
                    body.push('\n');
                }
            }
        }
    }
    let mut out = Vec::new();
    for (i, (info, line, body)) in fences.iter().enumerate() {
        if info == "ouro" {
            let output = fences
                .get(i + 1)
                .filter(|(next, _, _)| next == "output")
                .map(|(_, _, b)| b.clone());
            out.push((*line, body.clone(), output));
        }
    }
    assert!(out.len() > 10, "found only {} ouro blocks", out.len());
    out
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn files_in(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(repo_root().join(dir))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ouro"))
        .collect();
    v.sort();
    v
}

/// The `.ouro` files directly inside every `tests/fixtures/<construct>/<kind>/`.
fn kind_files(kind: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    for c in std::fs::read_dir(repo_root().join("tests/fixtures")).unwrap() {
        let dir = c.unwrap().path().join(kind);
        if dir.is_dir() {
            v.extend(files_in(&rel(&dir)));
        }
    }
    v.sort();
    v
}

fn rel(p: &Path) -> String {
    p.strip_prefix(repo_root())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn run_ouro(path: &Path) -> String {
    let target = std::env::var("OURO_TARGET_DIR").unwrap_or_else(|_| {
        format!(
            "{}/repos/ouro-target",
            std::env::var("HOME").unwrap_or_default()
        )
    });
    let out = Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(["run", path.to_str().unwrap()])
        .env("OURO_TARGET_DIR", target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{} failed:\n{}",
        path.display(),
        text(&out.stderr)
    );
    text(&out.stdout)
}

#[test]
fn guide_blocks_format_stably_and_still_run() {
    let dir = scratch("consistency_fmt");
    let mut problems = Vec::new();
    for (line, code, output) in guide_blocks() {
        let once = match ouro::pipeline::fmt::format_source(&code) {
            Ok(s) => s,
            Err(d) => {
                problems.push(format!(
                    "docs/guide.md:{line}: fmt rejects the block: {d:?}"
                ));
                continue;
            }
        };
        match ouro::pipeline::fmt::format_source(&once) {
            Ok(twice) if twice == once => {}
            _ => problems.push(format!("docs/guide.md:{line}: fmt is not idempotent")),
        }
        // Only blocks the formatter actually changes need running again.
        if let (Some(expected), true) = (&output, once != code) {
            let path = dir.join(format!("block_{line}.ouro"));
            std::fs::write(&path, &once).unwrap();
            let got = run_ouro(&path);
            if &got != expected {
                problems.push(format!(
                    "docs/guide.md:{line}: formatted block prints differently.\nexpected:\n{expected}\ngot:\n{got}"
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn warn_trap_and_guide_blocks_parse_with_tree_sitter() {
    if skip_tree_sitter() {
        return;
    }
    let dir = scratch("consistency_ts");
    let mut files: Vec<String> = ["warn", "trap"]
        .iter()
        .flat_map(|k| kind_files(k))
        .map(|p| rel(&p))
        .collect();
    for (line, code, _) in guide_blocks() {
        let path = dir.join(format!("guide_{line}.ouro"));
        std::fs::write(&path, code).unwrap();
        files.push(path.to_string_lossy().into_owned());
    }
    let problems: Vec<String> = files.iter().flat_map(|f| tree_sitter_problems(f)).collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Syntax-error fixtures that tree-sitter deliberately parses without an
/// ERROR node. The grammar drives highlighting, indentation and folding while
/// someone is typing, so it stays tolerant of what the compiler's lexer and
/// parser validate afterwards:
///
/// - layout the scanner doesn't police (stray indent, a dedent to no block,
///   tabs, a statement continued on a deeper line after `return`);
/// - literal and f-string-spec validation (leading zeros, `1__0`, ranges,
///   `{n:*>8}` and friends, a reused quote inside `{}`);
/// - nesting-depth limits (`rt_*`);
/// - chained comparisons (`a < b < c` is fine in Python's grammar).
///
/// The list must match exactly: a new gap fails the test, and so does closing
/// one without removing it here.
const LENIENT: &[&str] = &[
    "cascade_cut_return",
    "fstring_nested_same_quote",
    "fstring_spec_center",
    "fstring_spec_equals_align",
    "fstring_spec_fill",
    "fstring_spec_precision_d",
    "fstring_spec_precision_exp",
    "fstring_spec_precision_general",
    "fstring_spec_precision_no_digits",
    "fstring_spec_precision_no_f",
    "fstring_spec_precision_percent",
    "fstring_spec_precision_too_large",
    "fstring_spec_presentation_type",
    "fstring_spec_sign",
    "fstring_spec_underscore",
    "fstring_spec_width_too_large",
    "fstring_spec_zero_with_align",
    "fstring_spec_zero_with_comma",
    "fstring_spec_zero_without_width",
    "rt_003_nested_too_deeply",
    "rt_004_long_chain_too_deep",
    "rt_006_mixed_chains_too_deep",
    "syntax_bad_dedent",
    "syntax_bad_indent",
    "syntax_chained_comparison",
    "syntax_int_too_large",
    "syntax_number_literals",
    "syntax_tab_indent",
];

#[test]
fn syntax_error_fixtures_have_tree_sitter_errors() {
    if skip_tree_sitter() {
        return;
    }
    let mut clean = Vec::new();
    let mut syntax = 0;
    for path in kind_files("fail") {
        let src = std::fs::read_to_string(&path).unwrap();
        // The parser rejects the file: a syntax error (`ouro fmt` refuses it too).
        if ouro::pipeline::fmt::format_source(&src).is_ok() {
            continue;
        }
        syntax += 1;
        if tree_sitter_problems(&rel(&path)).is_empty() {
            clean.push(path.file_stem().unwrap().to_string_lossy().into_owned());
        }
    }
    assert!(syntax > 50, "found only {syntax} syntax-error fixtures");
    let new: Vec<&String> = clean
        .iter()
        .filter(|n| !LENIENT.contains(&n.as_str()))
        .collect();
    let stale: Vec<&&str> = LENIENT
        .iter()
        .filter(|n| !clean.iter().any(|c| c == **n))
        .collect();
    assert!(
        new.is_empty() && stale.is_empty(),
        "tree-sitter parses these syntax-error fixtures without an ERROR node; fix the \
         grammar or add them to LENIENT with a reason: {new:?}\n\
         these LENIENT entries now have errors (or no longer fail to parse); remove them: {stale:?}"
    );
}
