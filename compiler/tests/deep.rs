//! The deepest programs the parser accepts go through every library entry
//! point (including the editor features) on an ordinary (small) test thread without overflowing the stack:
//! each entry point provides its own large stack (`ouro::driver::stack`).

use ouro::driver::span::{FileId, SourceMap};
use ouro::pipeline::parser::{self, MAX_NESTING};
use ouro::{check_file, compile_file, format_source};

/// Programs nested as deeply as the parser allows, in several shapes.
fn deepest_programs() -> Vec<(&'static str, String)> {
    let n = MAX_NESTING - 2;
    let main = |body: String| {
        format!(
            "def same(x: int) -> int:\n    return x\n\n\ndef main() -> None:\n{body}    print(same(0))\n"
        )
    };
    let expr = |e: String| main(format!("    x = {e}\n    print(x)\n"));
    // Each `if` adds a statement and a block: two levels.
    let n_ifs = n / 2;
    let mut ifs = String::new();
    for i in 1..=n_ifs {
        ifs += &format!("{}if True:\n", "    ".repeat(i));
    }
    ifs += &format!("{}print(1)\n", "    ".repeat(n_ifs + 1));
    vec![
        (
            "parentheses",
            expr(format!("{}1{}", "(".repeat(n), ")".repeat(n))),
        ),
        ("addition chain", expr(format!("1{}", " + 1".repeat(n)))),
        ("negations", expr(format!("{}1", "-".repeat(n)))),
        (
            "conditional expressions",
            expr(format!("{}0", "1 if True else ".repeat(n))),
        ),
        (
            "nested calls",
            expr(format!("{}1{}", "same(".repeat(n), ")".repeat(n))),
        ),
        ("nested ifs", main(ifs)),
    ]
}

#[test]
fn deepest_programs_pass_every_entry_point_on_a_small_stack() {
    for (shape, src) in deepest_programs() {
        let parsed = parser::parse(FileId(0), &src);
        assert!(
            parsed.diagnostics.is_empty(),
            "{shape}: {:?}",
            parsed.diagnostics
        );
        // Walking the returned tree recursively on this thread is fine too.
        let _ = format!("{:?}", parsed.module);

        let mut map = SourceMap::new();
        let id = map.add(format!("{shape}.ouro"), src.clone());
        let diags = check_file(&map, id);
        assert!(diags.is_empty(), "{shape}: {diags:?}");
        assert!(compile_file(&map, id).is_ok(), "{shape}: doesn't compile");

        // Hover and go-to-definition at the end of the deepest line.
        let deepest = src.lines().max_by_key(|l| l.len()).unwrap();
        let line = src.lines().position(|l| l == deepest).unwrap();
        let position = serde_json::json!({ "line": line, "character": deepest.len() - 1 });
        let _ = ouro::lsp::hover(&src, &position);
        let _ = ouro::lsp::definition("file:///deep.ouro", &src, &position);

        let once = format_source(&src).unwrap_or_else(|d| panic!("{shape}: {d:?}"));
        assert_eq!(format_source(&once).as_ref(), Ok(&once), "{shape}");
    }
}

#[test]
fn compiler_panic_prints_only_the_ouro_message() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(["check", "tests/fixtures/functions/pass"])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
        .env("OURO_TEST_INTERNAL_PANIC", "1")
        .env_remove("OURO_ICE_DETAILS")
        .env_remove("RUST_BACKTRACE")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "internal compiler error: the compiler stopped unexpectedly. \
         This is a bug in Ouro, not in your program.\n"
    );
}
