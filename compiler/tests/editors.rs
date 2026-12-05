//! Editor support checks: the tree-sitter grammar in
//! `editors/tree-sitter-ouro` and the Neovim setup in `editors/nvim`.
//!
//! - **Parity:** every `tests/fixtures/pass/*.ouro` and `examples/**/*.ouro`
//!   parses with the tree-sitter grammar with no ERROR or MISSING nodes.
//! - **Generated files:** the committed `src/parser.c` (and friends) match
//!   what `tree-sitter generate` produces from `grammar.js`.
//! - **Corpus:** `tree-sitter test` passes.
//! - **Neovim:** a headless `nvim` loads the parser and checks highlights,
//!   indentation, and folding (`editors/nvim/test/check.lua`).
//! - **Neovim LSP:** a headless `nvim` with the freshly built `ouro` first
//!   on `PATH` attaches `ouro lsp`, gets live diagnostics that match
//!   `ouro check`, and formats on save exactly as `ouro fmt` does
//!   (`editors/nvim/test/lsp.lua`).
//! - **Neovim typing:** the same setup "types" each example under
//!   `examples/` in chunks and mid-line cuts, and keeps cascading
//!   diagnostics within per-file budgets (`editors/nvim/test/dogfood.lua`).
//!
//! The tree-sitter checks need the `tree-sitter` CLI (and `node` to
//! generate) and fail loudly without it; set `OURO_SKIP_TREE_SITTER=1` to
//! skip them explicitly. The Neovim check is skipped, with a message, only
//! when `nvim` is not installed. All checks need a C compiler (`cc`).
//!
//! Build products go to `editors/tree-sitter-ouro/build/` (gitignored).

mod common;

use common::*;
use std::path::Path;
use std::process::Command;

/// Every source file the grammar must accept, relative to the repo root.
fn parity_files() -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.extension().is_some_and(|e| e == "ouro") {
                let rel = path.strip_prefix(root).unwrap();
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    let root = repo_root();
    let mut files = Vec::new();
    for construct in std::fs::read_dir(root.join("tests/fixtures")).unwrap() {
        walk(&root, &construct.unwrap().path().join("pass"), &mut files);
    }
    walk(&root, &root.join("examples"), &mut files);
    files.sort();
    files
}

#[test]
fn every_fixture_parses_with_tree_sitter() {
    if skip_tree_sitter() {
        return;
    }
    let files = parity_files();
    assert!(!files.is_empty(), "no fixtures found");
    let problems: Vec<String> = files.iter().flat_map(|f| tree_sitter_problems(f)).collect();
    assert!(
        problems.is_empty(),
        "the tree-sitter grammar doesn't accept every passing fixture; update \
         editors/tree-sitter-ouro/grammar.js (then `tree-sitter generate`):\n{}",
        problems.join("\n")
    );
}

#[test]
fn parity_check_reports_a_broken_file() {
    if skip_tree_sitter() {
        return;
    }
    let original =
        std::fs::read_to_string(repo_root().join("tests/fixtures/control/pass/control_flow.ouro"))
            .unwrap();
    // Drop the `:` from the first function header.
    let broken = original.replacen(
        "def classify(n: int) -> str:",
        "def classify(n: int) -> str",
        1,
    );
    assert_ne!(original, broken);
    let rel = format!(
        "editors/tree-sitter-ouro/build/broken-{}.ouro",
        std::process::id()
    );
    std::fs::create_dir_all(build_dir()).unwrap();
    std::fs::write(repo_root().join(&rel), broken).unwrap();
    let problems = tree_sitter_problems(&rel);
    let _ = std::fs::remove_file(repo_root().join(&rel));
    assert!(
        !problems.is_empty(),
        "a broken fixture parsed without errors"
    );
    assert!(
        // The header is line 4; tree-sitter's recovery puts the ERROR node
        // at the header or the first body line.
        problems[0].starts_with(&format!("{rel}:4:"))
            || problems[0].starts_with(&format!("{rel}:5:")),
        "the problem should name the file and a position at the broken header: {problems:?}"
    );
}

#[test]
fn generated_parser_is_up_to_date() {
    if skip_tree_sitter() {
        return;
    }
    let dir = build_dir().join(format!("generate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["grammar.js", "tree-sitter.json"] {
        std::fs::copy(grammar_dir().join(file), dir.join(file)).unwrap();
    }
    let out = run(Command::new("tree-sitter")
        .arg("generate")
        .current_dir(&dir));
    assert!(
        out.status.success(),
        "`tree-sitter generate` failed:\n{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let mut stale = Vec::new();
    for file in [
        "parser.c",
        "grammar.json",
        "node-types.json",
        "tree_sitter/parser.h",
        "tree_sitter/alloc.h",
        "tree_sitter/array.h",
    ] {
        let fresh = std::fs::read(dir.join("src").join(file)).unwrap();
        let committed = std::fs::read(grammar_dir().join("src").join(file)).unwrap_or_default();
        if fresh != committed {
            stale.push(format!("src/{file}"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        stale.is_empty(),
        "editors/tree-sitter-ouro: {} out of date with grammar.js; run `tree-sitter generate` \
         in editors/tree-sitter-ouro and commit the result",
        stale.join(", ")
    );
}

#[test]
fn tree_sitter_corpus() {
    if skip_tree_sitter() {
        return;
    }
    let out = run(Command::new("tree-sitter")
        .arg("test")
        .env("NO_COLOR", "1")
        .current_dir(grammar_dir()));
    assert!(
        out.status.success(),
        "`tree-sitter test` failed in editors/tree-sitter-ouro:\n{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
}

#[test]
fn neovim_highlights_indents_and_folds() {
    if !on_path("nvim") {
        eprintln!("`nvim` is not installed: skipping the headless Neovim check");
        return;
    }
    let out = run(Command::new("nvim")
        .args([
            "--headless",
            "--clean",
            "-u",
            "editors/nvim/test/minimal_init.lua",
            "-l",
            "editors/nvim/test/check.lua",
        ])
        .env("OURO_PARSER", parser_library())
        .current_dir(repo_root()));
    assert!(
        out.status.success(),
        "the headless Neovim check failed ({}):\n{}{}",
        out.status,
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// Run a headless Neovim script from the repo root with the freshly built
/// `ouro` first on `PATH` and `ouro lsp` enabled. Panics with the script's
/// output if it exits nonzero.
fn run_nvim_lsp_script(script: &str, what: &str) {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ouro")).parent().unwrap();
    let path = std::env::join_paths(std::iter::once(bin_dir.to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    let mut child = Command::new("nvim")
        .args([
            "--headless",
            "--clean",
            "-u",
            "editors/nvim/test/minimal_init.lua",
            "-l",
            script,
        ])
        .env("OURO_PARSER", parser_library())
        .env("OURO_LSP", "1")
        .env("PATH", path)
        .current_dir(repo_root())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("failed to start nvim");
    // Never hang: kill Neovim after two minutes.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "the headless Neovim {what} failed ({}):\n{}{}",
        out.status,
        text(&out.stdout),
        text(&out.stderr)
    );
}

#[test]
fn neovim_lsp_diagnostics_and_format_on_save() {
    if !on_path("nvim") {
        eprintln!("`nvim` is not installed: skipping the headless Neovim LSP check");
        return;
    }
    run_nvim_lsp_script("editors/nvim/test/lsp.lua", "LSP check");
}

/// Type every example into the editor in chunks and cuts (see
/// `editors/nvim/test/dogfood.lua`): cascading diagnostics must stay within
/// the per-file budgets in `dogfood_budget.json`, and each finished file
/// must have no diagnostics, working hover and go-to-definition, and be
/// unchanged by format-on-save. When a fix lowers a count, lower the budget.
#[test]
fn neovim_typing_examples_stays_within_cascade_budgets() {
    if !on_path("nvim") {
        eprintln!("`nvim` is not installed: skipping the headless Neovim typing check");
        return;
    }
    run_nvim_lsp_script("editors/nvim/test/dogfood.lua", "typing check");
}
