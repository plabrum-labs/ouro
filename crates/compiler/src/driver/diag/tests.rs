use super::*;

#[test]
fn renders_header_location_and_caret() {
    let mut map = SourceMap::new();
    let src = "# add\n\ndef add(a: int, b: int) -> int\n    return a + b\n";
    let f = map.add("tests/x.ouro", src);
    let pos = src.find("int\n").unwrap() + 3;
    let d = Diagnostic::error(
        Span::point(f, pos),
        "expected `:` after the function header",
    );
    let expected = "\
error: expected `:` after the function header
  --> tests/x.ouro:3:31
   |
 3 | def add(a: int, b: int) -> int
   |                               ^
";
    assert_eq!(d.render(&map), expected);
}

#[test]
fn renders_labels_and_notes() {
    let mut map = SourceMap::new();
    let src = "x = 1\ny = x\n";
    let f = map.add("a.ouro", src);
    let d = Diagnostic::error(Span::new(f, 6, 7), "bad")
        .with_primary_label("here")
        .with_label(Span::new(f, 0, 1), "defined here")
        .with_note("a note");
    let expected = "\
error: bad
  --> a.ouro:2:1
   |
 2 | y = x
   | ^ here
   |
 1 | x = 1
   | - defined here
   |
   = note: a note
";
    assert_eq!(d.render(&map), expected);
}

#[test]
fn labels_on_the_primary_line_share_its_snippet() {
    let mut map = SourceMap::new();
    let f = map.add("a.ouro", "x = a * b\n");
    let d = Diagnostic::error(Span::new(f, 4, 5), "mix")
        .with_primary_label("this is `int`")
        .with_label(Span::new(f, 8, 9), "this is `float`");
    let expected = "\
error: mix
  --> a.ouro:1:5
   |
 1 | x = a * b
   |     ^ this is `int`
   |         - this is `float`
";
    assert_eq!(d.render(&map), expected);
}

#[test]
fn long_line_windows() {
    let w = |col, len| {
        let w = Window::around(col, len);
        (w.start, w.end)
    };
    // Short enough: the whole line.
    assert_eq!(w(100, 120), (0, 120));
    // Near the start: cut on the right only.
    assert_eq!(w(5, 300), (0, 120));
    // Near the end: cut on the left only.
    assert_eq!(w(290, 300), (180, 300));
    // In the middle: cut on both sides, with context on the left.
    assert_eq!(w(150, 300), (110, 230));
    // A cut of three columns or less shows them instead.
    assert_eq!(w(42, 123), (0, 123));
}

#[test]
fn labels_on_a_cut_line_share_its_window() {
    let mut map = SourceMap::new();
    let src = format!("x = {}a * b{}\n", "y + ".repeat(40), " + y".repeat(40));
    let f = map.add("a.ouro", src.clone());
    let a = src.find("a *").unwrap();
    let d = Diagnostic::error(Span::new(f, a, a + 1), "mix")
        .with_primary_label("this is `int`")
        .with_label(Span::new(f, a + 4, a + 5), "this is `float`");
    let shown = d.render(&map);
    let lines: Vec<&str> = shown.lines().collect();
    assert!(
        lines[3].starts_with(" 1 | ...") && lines[3].ends_with("..."),
        "{shown}"
    );
    let col = |line: &str, c: char| line.find(c).unwrap();
    assert_eq!(col(lines[4], '^'), col(lines[3], 'a'), "{shown}");
    assert_eq!(col(lines[5], '-'), col(lines[3], 'b'), "{shown}");
}

#[test]
fn caret_under_tab_expanded_text() {
    let mut map = SourceMap::new();
    let f = map.add("a.ouro", "def f() -> None:\n\tpass\n");
    let d = Diagnostic::error(Span::new(f, 17, 18), "tab");
    let rendered = d.render(&map);
    assert!(
        rendered.contains(" 2 |     pass\n   | ^^^^\n"),
        "{rendered}"
    );
}
