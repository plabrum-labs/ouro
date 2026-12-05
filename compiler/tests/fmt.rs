//! Formatter tests.
//!
//! - Every fixture that parses (`tests/fixtures/**/*.ouro`, `examples/**`,
//!   `tests/fmt/**`): formatting is idempotent, preserves the AST (spans
//!   ignored), and keeps every comment with the same text in the same place
//!   (see [`placements`]).
//! - `ouro fmt --check tests/fixtures/pass` exits 0.
//! - `tests/fmt/NAME.in.ouro` formats to exactly `NAME.out.ouro`
//!   (`UPDATE_SNAPSHOTS=1 cargo test` rewrites the `.out.ouro` files).

use std::path::{Path, PathBuf};
use std::process::Command;

use ouro::driver::span::FileId;
use ouro::format_source;
use ouro::pipeline::ast::*;
use ouro::pipeline::lexer::{self, TokenKind};
use ouro::pipeline::parser;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn updating() -> bool {
    std::env::var_os("UPDATE_SNAPSHOTS").is_some_and(|v| v != "0" && !v.is_empty())
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.map(|e| e.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.file_name().unwrap().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "ouro") {
            out.push(path);
        }
    }
}

/// Every `.ouro` file the formatter should handle.
fn all_sources() -> Vec<PathBuf> {
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["tests/fixtures", "examples", "tests/fmt"] {
        collect(&root.join(dir), &mut files);
    }
    files
}

/// The AST's debug form with every span removed.
fn ast_shape(src: &str) -> String {
    let parsed = parser::parse(FileId(0), src);
    let debug = format!("{:#?}", parsed.module);
    let mut out = String::new();
    let mut rest = debug.as_str();
    while let Some(i) = rest.find("Span {") {
        out.push_str(&rest[..i]);
        let close = rest[i..].find('}').unwrap();
        rest = &rest[i + close + 1..];
    }
    out.push_str(rest);
    out
}

/// Where each comment sits, in terms that don't depend on layout:
///
/// - its text, and whether it is on its own line or ends a line of code;
/// - the gap between tokens it sits in: how many tokens precede it, not
///   counting commas (the formatter adds and removes trailing commas) or
///   layout tokens. With the same tree, this fixes the nodes before and
///   after it;
/// - for an own-line comment, how many blocks it is inside: a block holds a
///   comment that lies within it, or that follows its last statement with
///   nothing but comments indented deeper than its header in between.
fn placements(src: &str) -> Vec<(String, bool, usize, usize)> {
    let lexed = lexer::lex(FileId(0), src);
    let parsed = parser::parse(FileId(0), src);
    let tokens: Vec<_> = lexed
        .tokens
        .iter()
        .filter(|t| {
            !matches!(
                t.kind,
                TokenKind::Newline
                    | TokenKind::Indent
                    | TokenKind::Dedent
                    | TokenKind::Eof
                    | TokenKind::Comma
            )
        })
        .collect();
    let line_start = |pos: usize| src[..pos].rfind('\n').map_or(0, |i| i + 1);
    let col = |pos: usize| pos - line_start(pos);
    let own_line = |pos: usize| src[line_start(pos)..pos].trim().is_empty();

    // (header column, body start, body end) of every block.
    let mut blocks = Vec::new();
    fn walk(b: &Block, header_col: usize, src: &str, out: &mut Vec<(usize, usize, usize)>) {
        out.push((header_col, b.span.start, b.span.end));
        for s in &b.stmts {
            if let StmtKind::If {
                branches,
                else_body,
            } = &s.kind
            {
                let c = s.span.start - src[..s.span.start].rfind('\n').map_or(0, |i| i + 1);
                for br in branches {
                    walk(&br.body, c, src, out);
                }
                if let Some(e) = else_body {
                    walk(e, c, src, out);
                }
            }
        }
    }
    for d in &parsed.module.decls {
        if let Some(b) = &d.body {
            walk(b, col(d.span.start), src, &mut blocks);
        }
        // A record's body holds comments like a block does.
        if let (Some(first), Some(last)) = (d.members.first(), d.members.last()) {
            blocks.push((col(d.span.start), first.span().start, last.span().end));
        }
        for m in &d.members {
            if let Member::Decl(md) = m {
                if let Some(b) = &md.body {
                    walk(b, col(md.span.start), src, &mut blocks);
                }
            }
        }
    }

    let comments = &lexed.comments;
    comments
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let gap = tokens.iter().filter(|t| t.span.end <= c.span.start).count();
            let own = own_line(c.span.start);
            let depth = if own {
                blocks
                    .iter()
                    .filter(|&&(hc, start, end)| {
                        start <= c.span.start
                            && (c.span.start < end
                                || (!tokens
                                    .iter()
                                    .any(|t| t.span.start >= end && t.span.end <= c.span.start)
                                    && comments[..=i]
                                        .iter()
                                        .all(|o| o.span.start < end || col(o.span.start) > hc)))
                    })
                    .count()
            } else {
                0
            };
            (c.text.clone(), own, gap, depth)
        })
        .collect()
}

#[test]
fn formatting_is_stable_and_preserves_code_and_comments() {
    let mut failures = Vec::new();
    let mut formatted_any = 0;
    for path in all_sources() {
        let shown = path
            .strip_prefix(repo_root())
            .unwrap()
            .display()
            .to_string();
        let src = std::fs::read_to_string(&path).unwrap();
        let Ok(once) = format_source(&src) else {
            continue; // Syntax errors: the formatter refuses.
        };
        formatted_any += 1;
        match format_source(&once) {
            Ok(twice) if twice == once => {}
            Ok(twice) => failures.push(format!(
                "{shown}: not idempotent\n--- first\n{once}--- second\n{twice}"
            )),
            Err(d) => failures.push(format!("{shown}: output doesn't parse: {d:?}\n{once}")),
        }
        if ast_shape(&src) != ast_shape(&once) {
            failures.push(format!("{shown}: formatting changed the AST\n{once}"));
        }
        let (before, after) = (placements(&src), placements(&once));
        if before != after {
            failures.push(format!(
                "{shown}: comments moved\n  before: {before:?}\n  after:  {after:?}\n{once}"
            ));
        }
        if once
            .lines()
            .any(|l| l.ends_with(' ') && !l.trim_start().starts_with('#'))
        {
            failures.push(format!("{shown}: trailing whitespace\n{once}"));
        }
    }
    assert!(formatted_any > 20, "too few fixtures parsed");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn formatter_cases() {
    let dir = repo_root().join("tests/fmt");
    let mut inputs = Vec::new();
    collect(&dir, &mut inputs);
    inputs.retain(|p| p.to_string_lossy().ends_with(".in.ouro"));
    // OURO_FIXTURES=<construct> keeps only `tests/fmt/<construct>.*` files.
    if let Some(c) = std::env::var("OURO_FIXTURES")
        .ok()
        .filter(|c| !c.is_empty())
    {
        let prefix = format!("{c}.");
        inputs.retain(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
        });
    }
    let filtered = std::env::var("OURO_FIXTURES").is_ok_and(|c| !c.is_empty());
    assert!(
        filtered || !inputs.is_empty(),
        "no tests/fmt/*.in.ouro cases"
    );
    let mut failures = Vec::new();
    for input in inputs {
        let out_path = PathBuf::from(input.to_string_lossy().replace(".in.ouro", ".out.ouro"));
        let src = std::fs::read_to_string(&input).unwrap();
        let actual = match format_source(&src) {
            Ok(s) => s,
            Err(d) => {
                failures.push(format!("{}: doesn't parse: {d:?}", input.display()));
                continue;
            }
        };
        if updating() {
            std::fs::write(&out_path, &actual).unwrap();
            continue;
        }
        match std::fs::read_to_string(&out_path) {
            Ok(expected) if expected == actual => {}
            Ok(expected) => failures.push(format!(
                "{}: output differs from {}\n--- expected\n{expected}--- actual\n{actual}",
                input.display(),
                out_path.display()
            )),
            Err(_) => failures.push(format!(
                "{}: missing {} (run with UPDATE_SNAPSHOTS=1)\n--- actual\n{actual}",
                input.display(),
                out_path.display()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn ouro(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("failed to run ouro")
}

#[test]
fn pass_fixtures_are_formatted() {
    let root = repo_root().join("tests/fixtures");
    let mut dirs: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|c| c.unwrap().path().join("pass"))
        .filter(|d| d.is_dir())
        .map(|d| {
            format!(
                "tests/fixtures/{}/pass",
                d.parent().unwrap().file_name().unwrap().to_string_lossy()
            )
        })
        .collect();
    dirs.sort();
    for d in &dirs {
        let out = ouro(&["fmt", "--check", d]);
        assert!(
            out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(),
            "`ouro fmt --check {d}` failed ({}):\n{}{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A scratch directory under the build's target directory.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn fmt_rewrites_and_check_reports() {
    let dir = scratch("fmt_cli");
    let messy = dir.join("messy.ouro");
    let tidy = dir.join("tidy.ouro");
    std::fs::write(&messy, "def main()->None:\n  print('hi')\n").unwrap();
    std::fs::write(&tidy, "def main() -> None:\n    print(\"hi\")\n").unwrap();
    let d = dir.to_str().unwrap();

    let out = ouro(&["fmt", "--check", d]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout, format!("would reformat: {}\n", messy.display()));
    assert_eq!(
        std::fs::read_to_string(&messy).unwrap(),
        "def main()->None:\n  print('hi')\n",
        "--check must not write"
    );

    let out = ouro(&["fmt", d]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        std::fs::read_to_string(&messy).unwrap(),
        "def main() -> None:\n    print(\"hi\")\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("reformatted: {}\n", messy.display())
    );

    let out = ouro(&["fmt", "--check", d]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty());
}

#[test]
fn fmt_refuses_files_with_syntax_errors() {
    let dir = scratch("fmt_syntax_error");
    let file = dir.join("broken.ouro");
    let src = "def main() -> None:\n    x = (1 +\n";
    std::fs::write(&file, src).unwrap();
    let path = file.to_str().unwrap();
    for args in [vec!["fmt", path], vec!["fmt", "--check", path]] {
        let out = ouro(&args);
        assert_eq!(out.status.code(), Some(1));
        let check = ouro(&["check", path]);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&check.stderr),
            "fmt should print the same diagnostics as check"
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains("error"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), src);
    }
}
