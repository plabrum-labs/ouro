use crate::pipeline::sema::checker::tests::diags;

const QUERY: &str = "record Query:\n    text: str\n\n    def where(self, c: str) -> Query: ...\n\n    property size(self) -> int: ...\n\n\ndef later(x: int) -> int: ...\n\n\n";

#[test]
fn a_stub_cant_be_called_or_referenced() {
    let src = format!(
        "{QUERY}def main() -> None:\n    q = Query(text=\"a\")\n    _ = q.where(\"x\")\n    _ = q.size\n    _ = later(1)\n    f = later\n    _ = f(2)\n"
    );
    assert_eq!(
        diags(&src),
        [
            "`Query.where` is declared but not written yet",
            "`Query.size` is declared but not written yet",
            "`later` is declared but not written yet",
            "`later` is declared but not written yet",
        ]
    );
}

#[test]
fn a_hook_implementation_needs_a_body() {
    assert_eq!(
        diags("contract Named:\n    def name(self) -> str\n\n\nrecord A implements Named:\n    x: int\n\n    def name(self) -> str: ...\n"),
        ["`A.name` implements a contract's hook, so it needs a body, not `...`"]
    );
}

#[test]
fn a_contract_hook_isnt_written_with_dots() {
    assert_eq!(
        diags("contract Named:\n    def name(self) -> str: ...\n"),
        ["a hook without a body is already required: drop the `: ...`"]
    );
}

#[test]
fn an_uncalled_stub_is_quiet_and_not_generated() {
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let text = format!("{QUERY}def main() -> None:\n    print(Query(text=\"a\").text)\n");
    let read = |_: &Path| -> Result<String, String> { Ok(text.clone()) };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    assert!(a.diagnostics.is_empty(), "{:?}", a.diagnostics);
    let rust = crate::pipeline::codegen::generate(&a.program.module, &a.typed, &map);
    assert!(
        !rust.contains("f_later") && !rust.contains("f_where"),
        "{rust}"
    );
}
