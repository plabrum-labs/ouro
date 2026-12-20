use super::*;
use crate::driver::span::FileId;

#[test]
fn positions_count_utf16_units() {
    // 'é' is 2 bytes / 1 unit; '😀' is 4 bytes / 2 units.
    let text = "ab\né😀x\n";
    let index = LineIndex::new(text);
    assert_eq!(index.line_col(0), (0, 0));
    assert_eq!(index.line_col(3), (1, 0));
    assert_eq!(index.line_col(5), (1, 1));
    assert_eq!(index.line_col(9), (1, 3));
    // Inside a character: clamped back to its start.
    assert_eq!(index.line_col(6), (1, 1));
    // Past the end: clamped to the end.
    assert_eq!(index.line_col(100), (2, 0));
}

#[test]
fn offsets_from_utf16_positions() {
    let text = "ab\né😀x\n";
    let index = LineIndex::new(text);
    assert_eq!(index.offset(0, 0), Some(0));
    assert_eq!(index.offset(1, 1), Some(5));
    assert_eq!(index.offset(1, 3), Some(9));
    // Past the end of a line: the line's end.
    assert_eq!(index.offset(0, 99), Some(2));
    assert_eq!(index.offset(1, 99), Some(10));
    assert_eq!(index.offset(2, 0), Some(11));
    assert_eq!(index.offset(3, 0), None);
    for pos in [0, 1, 2, 3, 5, 9, 10, 11] {
        let (l, c) = index.line_col(pos);
        assert_eq!(index.offset(l, c), Some(pos));
    }
}

#[test]
fn labels_and_notes_become_related_information() {
    let text = "x = 1\ny = x\n";
    let d = Diagnostic::error(Span::new(FileId(0), 6, 7), "bad")
        .with_primary_label("here")
        .with_label(Span::new(FileId(0), 0, 1), "defined here")
        .with_note("a note");
    let out = to_lsp_diagnostics("file:///a.ouro", text, &[d]);
    assert_eq!(
        out[0],
        json!({
            "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 1 } },
            "severity": 1,
            "source": "ouro",
            "message": "bad",
            "relatedInformation": [
                { "location": { "uri": "file:///a.ouro", "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 1 } } }, "message": "here" },
                { "location": { "uri": "file:///a.ouro", "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } } }, "message": "defined here" },
                { "location": { "uri": "file:///a.ouro", "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 1 } } }, "message": "note: a note" },
            ],
        })
    );
}

#[test]
fn formatting_a_broken_file_gives_no_edits() {
    assert_eq!(format("def f(:\n"), json!([]));
    assert_eq!(format("def f() -> None:\n    pass\n"), json!([]));
    let edits = format("def f()->None:\n    pass\n");
    assert_eq!(edits[0]["newText"], "def f() -> None:\n    pass\n");
    assert_eq!(
        edits[0]["range"]["end"],
        json!({ "line": 2, "character": 0 })
    );
}

#[test]
fn a_raising_call_in_a_copied_default_hook_is_one_token() {
    let src = "\
record TooBig:
    n: int


def check(n: int) -> int raises TooBig:
    if n > 10:
        raise TooBig(n=n)
    return n


contract Sized:
    def size(self) -> int

    def checked(self) -> int raises TooBig:
        return check(self.size())


record A implements Sized:
    n: int

    def size(self) -> int:
        return self.n


record B implements Sized:
    n: int

    def size(self) -> int:
        return self.n
";
    assert_eq!(
        semantic_tokens(src)["data"],
        serde_json::json!([14, 15, 5, 0, 1])
    );
}
