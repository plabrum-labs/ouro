//! `docs/guide.md`, tested.
//!
//! - Every ```` ```ouro ```` block passes `ouro check`.
//! - A block directly followed by an ```` ```output ```` block is also run
//!   (`ouro run`), and its stdout must equal the output block.
//! - Every name in `Builtin::ALL` has a `### \`name...\`` heading in the
//!   "Built-in reference" section, so a new built-in can't go undocumented.
//!
//! Blocks marked ```` ```text ```` are illustrations (several files, shell
//! lines) and aren't run. Runnable blocks build into the shared target
//! directory (`OURO_TARGET_DIR`, or `~/repos/ouro-target`).

mod common;

use common::{repo_root, text};
use ouro::pipeline::sema::resolve::Builtin;
use std::path::PathBuf;
use std::process::Command;

struct Block {
    /// 1-based line of the opening fence.
    line: usize,
    code: String,
    /// The expected stdout, when an `output` block follows.
    output: Option<String>,
}

fn guide() -> String {
    std::fs::read_to_string(repo_root().join("docs/guide.md")).expect("can't read docs/guide.md")
}

/// The fenced blocks of the guide, as (info string, first line, body).
fn fences(src: &str) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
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
                    out.push(open.take().unwrap());
                } else {
                    body.push_str(line);
                    body.push('\n');
                }
            }
        }
    }
    assert!(open.is_none(), "unterminated code block in docs/guide.md");
    out
}

fn ouro_blocks(src: &str) -> Vec<Block> {
    let fs = fences(src);
    let mut out = Vec::new();
    for (i, (info, line, code)) in fs.iter().enumerate() {
        if info != "ouro" {
            continue;
        }
        let output = match fs.get(i + 1) {
            Some((next, _, body)) if next == "output" => Some(body.clone()),
            _ => None,
        };
        out.push(Block {
            line: *line,
            code: code.clone(),
            output,
        });
    }
    out
}

fn target_dir() -> String {
    std::env::var("OURO_TARGET_DIR").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/repos/ouro-target")
    })
}

fn scratch_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("guide");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn every_ouro_block_checks_and_outputs_match() {
    let src = guide();
    let blocks = ouro_blocks(&src);
    assert!(blocks.len() > 10, "found only {} ouro blocks", blocks.len());
    let dir = scratch_dir();
    let mut problems = Vec::new();
    for b in &blocks {
        let path = dir.join(format!("block_{}.ouro", b.line));
        std::fs::write(&path, &b.code).unwrap();
        let cmd = if b.output.is_some() { "run" } else { "check" };
        let out = Command::new(env!("CARGO_BIN_EXE_ouro"))
            .args([cmd, path.to_str().unwrap()])
            .env("OURO_TARGET_DIR", target_dir())
            .output()
            .expect("failed to run ouro");
        if !out.status.success() {
            problems.push(format!(
                "docs/guide.md:{}: `ouro {cmd}` failed:\n{}",
                b.line,
                text(&out.stderr)
            ));
            continue;
        }
        if let Some(expected) = &b.output {
            let got = text(&out.stdout);
            if &got != expected {
                problems.push(format!(
                    "docs/guide.md:{}: output differs.\nexpected:\n{expected}\ngot:\n{got}",
                    b.line
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_builtin_is_in_the_reference() {
    let src = guide();
    let start = src
        .find("\n## 4. Built-in reference")
        .expect("no `## 4. Built-in reference` section");
    let rest = &src[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |i| i + 3);
    let section = &rest[..end];
    let headings: Vec<&str> = section.lines().filter(|l| l.starts_with("### `")).collect();
    let mut missing = Vec::new();
    for b in Builtin::ALL {
        let name = b.name();
        let documented = headings.iter().any(|h| {
            h["### `".len()..]
                .strip_prefix(name)
                .is_some_and(|after| after.starts_with(['`', '(', '[', ' ', '.']))
        });
        if !documented {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "built-ins missing a `### `name`` heading in the guide's reference: {missing:?}"
    );
}
