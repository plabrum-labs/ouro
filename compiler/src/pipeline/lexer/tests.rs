use super::*;
use TokenKind as T;

fn kinds(src: &str) -> Vec<TokenKind> {
    let out = lex(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    out.tokens.into_iter().map(|t| t.kind).collect()
}

fn name(s: &str) -> TokenKind {
    T::Name(s.to_string())
}

#[test]
fn lambda_tokens() {
    assert_eq!(
        kinds("fn(x) => x\n"),
        vec![
            T::Fn,
            T::LParen,
            name("x"),
            T::RParen,
            T::FatArrow,
            name("x"),
            T::Newline,
            T::Eof
        ]
    );
    // `==` and `->` are unaffected.
    assert_eq!(kinds("a == b -> c\n")[1..4], [T::EqEq, name("b"), T::Arrow]);
}

#[test]
fn indent_dedent() {
    let src = "def f() -> int:\n    if x:\n        return 1\n    return 2\n";
    assert_eq!(
        kinds(src),
        vec![
            T::Def,
            name("f"),
            T::LParen,
            T::RParen,
            T::Arrow,
            name("int"),
            T::Colon,
            T::Newline,
            T::Indent,
            T::If,
            name("x"),
            T::Colon,
            T::Newline,
            T::Indent,
            T::Return,
            T::Int(1),
            T::Newline,
            T::Dedent,
            T::Return,
            T::Int(2),
            T::Newline,
            T::Dedent,
            T::Eof,
        ]
    );
}

#[test]
fn dedents_at_eof_without_trailing_newline() {
    assert_eq!(
        kinds("def f() -> None:\n    pass"),
        vec![
            T::Def,
            name("f"),
            T::LParen,
            T::RParen,
            T::Arrow,
            T::None,
            T::Colon,
            T::Newline,
            T::Indent,
            T::Pass,
            T::Newline,
            T::Dedent,
            T::Eof,
        ]
    );
}

#[test]
fn blank_and_comment_lines_produce_nothing() {
    let src = "# top\n\ndef f() -> None:\n\n    # inside\n    pass  # trailing\n\n";
    let out = lex(FileId(0), src);
    let ks: Vec<_> = out.tokens.iter().map(|t| t.kind.clone()).collect();
    assert_eq!(
        ks,
        vec![
            T::Def,
            name("f"),
            T::LParen,
            T::RParen,
            T::Arrow,
            T::None,
            T::Colon,
            T::Newline,
            T::Indent,
            T::Pass,
            T::Newline,
            T::Dedent,
            T::Eof,
        ]
    );
    let texts: Vec<_> = out.comments.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, vec!["# top", "# inside", "# trailing"]);
    assert_eq!(
        &src[out.comments[2].span.start..out.comments[2].span.end],
        "# trailing"
    );
}

#[test]
fn newlines_ignored_in_brackets() {
    let src = "x = f(\n    1,\n    2,\n)\ny = 3\n";
    assert_eq!(
        kinds(src),
        vec![
            name("x"),
            T::Assign,
            name("f"),
            T::LParen,
            T::Int(1),
            T::Comma,
            T::Int(2),
            T::Comma,
            T::RParen,
            T::Newline,
            name("y"),
            T::Assign,
            T::Int(3),
            T::Newline,
            T::Eof,
        ]
    );
}

#[test]
fn numbers() {
    assert_eq!(
        kinds("1_000 0x1f 0b101 0o17 1.5 2e3 1.5e-2"),
        vec![
            T::Int(1000),
            T::Int(31),
            T::Int(5),
            T::Int(15),
            T::Float(1.5),
            T::Float(2000.0),
            T::Float(0.015),
            T::Newline,
            T::Eof,
        ]
    );
    assert_eq!(kinds("9223372036854775807")[0], T::Int(i64::MAX));
    // Python accepts these.
    assert_eq!(
        kinds("0 00 0_0 0.5 007.5 0e0 0x_1f 1_000_000 1_0.0_1 1e1_0")[..10],
        [
            T::Int(0),
            T::Int(0),
            T::Int(0),
            T::Float(0.5),
            T::Float(7.5),
            T::Float(0.0),
            T::Int(31),
            T::Int(1_000_000),
            T::Float(10.01),
            T::Float(1e10),
        ]
    );
}

#[test]
fn number_literal_mistakes_python_rejects() {
    for (src, msg) in [
        ("007", "leading zeros"),
        ("01", "leading zeros"),
        ("0_7", "leading zeros"),
        ("1__0", "invalid decimal literal"),
        ("1_", "invalid decimal literal"),
        ("1_.5", "invalid decimal literal"),
        ("1.5_", "invalid decimal literal"),
        ("1_e5", "invalid decimal literal"),
        ("0x__1", "invalid hexadecimal literal"),
        ("0x1_", "invalid hexadecimal literal"),
        ("0b1__0", "invalid binary literal"),
        ("0o7_", "invalid octal literal"),
    ] {
        let out = lex(FileId(0), &format!("x = {src}\n"));
        assert_eq!(out.diagnostics.len(), 1, "{src}: {:?}", out.diagnostics);
        assert!(
            out.diagnostics[0].message.starts_with(msg),
            "{src}: {}",
            out.diagnostics[0].message
        );
        assert_eq!(out.tokens[2].kind, T::Error, "{src}");
    }
}

#[test]
fn int_too_large_is_an_error_token() {
    let out = lex(FileId(0), "x = 9223372036854775809\n");
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.tokens[2].kind, T::Error);
    // One more than the largest `int` is left to the parser, which
    // accepts it only right after a unary minus.
    let out = lex(FileId(0), "x = 9223372036854775808\n");
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.tokens[2].kind, T::IntMinMagnitude);
}

#[test]
fn strings_and_escapes() {
    assert_eq!(
        kinds(r#"'a\n' "b\"c" "\x41\u00e9\t""#)[..3],
        [
            T::Str("a\n".into()),
            T::Str("b\"c".into()),
            T::Str("Aé\t".into())
        ]
    );
}

#[test]
fn keywords_operators_and_reserved() {
    assert_eq!(
        kinds("a is not None and b != c or not d // e ** f\nwhile x += 1"),
        vec![
            name("a"),
            T::Is,
            T::Not,
            T::None,
            T::And,
            name("b"),
            T::NotEq,
            name("c"),
            T::Or,
            T::Not,
            name("d"),
            T::SlashSlash,
            name("e"),
            T::StarStar,
            name("f"),
            T::Newline,
            T::Reserved("while"),
            name("x"),
            T::AugAssign("+="),
            T::Int(1),
            T::Newline,
            T::Eof,
        ]
    );
}

#[test]
fn fstring_pieces_and_spans() {
    let src = "f\"a {x + 1} b {{c}} {g(y)}\"";
    let out = lex(FileId(0), src);
    assert!(out.diagnostics.is_empty());
    let T::FStr(pieces) = &out.tokens[0].kind else {
        panic!("{:?}", out.tokens)
    };
    let shown: Vec<String> = pieces
        .iter()
        .map(|p| match p {
            FStrPiece::Lit(s, _) => format!("lit:{s}"),
            FStrPiece::Expr(sp, _) => format!("expr:{}", &src[sp.start..sp.end]),
        })
        .collect();
    assert_eq!(
        shown,
        vec!["lit:a ", "expr:x + 1", "lit: b {c} ", "expr:g(y)"]
    );
}

#[test]
fn fstring_embedded_expression_has_file_offsets() {
    let src = "f\"{a  +  bb}\"";
    let out = lex(FileId(0), src);
    let T::FStr(pieces) = &out.tokens[0].kind else {
        panic!()
    };
    let FStrPiece::Expr(span, _) = pieces[0] else {
        panic!()
    };
    let sub = lex_fstring_expr(src, span);
    let spans: Vec<(TokenKind, usize, usize)> = sub
        .tokens
        .into_iter()
        .map(|t| (t.kind, t.span.start, t.span.end))
        .collect();
    assert_eq!(
        spans,
        vec![
            (name("a"), 3, 4),
            (T::Plus, 6, 7),
            (name("bb"), 9, 11),
            (T::Eof, 11, 11)
        ]
    );
}

#[test]
fn fstring_errors() {
    for (src, msg) in [
        ("f\"{x\"\n", "never closed"),
        ("f\"}\"\n", "single `}`"),
        ("f\"{}\"\n", "empty `{}`"),
        ("f\"{x:^3}\"\n", "unsupported format spec `^3`"),
        ("f\"{\"a\"}\"\n", "use `'a'`"),
        ("f'{'a'}'\n", "use `\"a\"`"),
        ("f\"{\"it's\"} {x}\"\n", "use `'it\\'s'`"),
        ("f\"{x\" + y\n", "never closed"),
    ] {
        let out = lex(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 1, "{src}: {:?}", out.diagnostics);
        assert!(
            out.diagnostics[0].message.contains(msg),
            "{src}: {}",
            out.diagnostics[0].message
        );
    }
}

/// The spec of the only placeholder in `src`, or the one diagnostic.
fn spec_of(src: &str) -> Result<Option<FormatSpec>, String> {
    let out = lex(FileId(0), src);
    if let Some(d) = out.diagnostics.first() {
        assert_eq!(out.diagnostics.len(), 1, "{src}: {:?}", out.diagnostics);
        let shown = &src[d.span.start..d.span.end];
        return Err(format!("{} @{shown}", d.message));
    }
    let T::FStr(pieces) = &out.tokens[0].kind else {
        panic!("{src}: {:?}", out.tokens)
    };
    match &pieces[..] {
        [FStrPiece::Expr(_, spec)] => Ok(spec.clone()),
        _ => panic!("{src}: {pieces:?}"),
    }
}

#[test]
fn format_specs_accepted() {
    let spec = |s: &str| spec_of(&format!("f\"{{x:{s}}}\"")).unwrap().unwrap();
    let shape = |s: &str| {
        let f = spec(s);
        (f.align, f.zero, f.width, f.grouping)
    };
    use Align::{Left, Right};
    assert_eq!(shape(">4"), (Some(Right), false, Some(4), false));
    assert_eq!(shape("<12"), (Some(Left), false, Some(12), false));
    assert_eq!(shape("4"), (None, false, Some(4), false));
    assert_eq!(shape("02"), (None, true, Some(2), false));
    assert_eq!(shape(","), (None, false, None, true));
    assert_eq!(shape(">12,"), (Some(Right), false, Some(12), true));
    assert_eq!(shape(">"), (Some(Right), false, None, false));
    // The span covers the spec text.
    let f = spec(">4");
    assert_eq!((f.span.start, f.span.end), (5, 7));
    // `:` inside brackets, and `!=` and `==`, are part of the expression.
    assert_eq!(spec_of("f\"{f(a, b)}\""), Ok(None));
    assert_eq!(spec_of("f\"{a != b}\""), Ok(None));
    assert_eq!(spec_of("f\"{a == b}\""), Ok(None));
    assert!(spec_of("f\"{g(x):>14}\"").unwrap().is_some());
    assert!(spec_of("f\"{'Year':>4}\"").unwrap().is_some());
}

#[test]
fn format_specs_rejected() {
    let err = |s: &str| spec_of(s).unwrap_err();
    for spec in [
        "^8", "*>8", "0<5", "+", "-5", " 5", "#x", "x", "d", "s", "%", "_", "=8", ">8_", "00",
        "004", ",4", "e",
    ] {
        assert_eq!(
            err(&format!("f\"{{x:{spec}}}\"")),
            format!("unsupported format spec `{spec}` @{spec}")
        );
    }
    for spec in [".2", ".f", ".2e", ".2g", ".2%", ".2d", ".2f ", "..2f"] {
        assert!(err(&format!("f\"{{x:{spec}}}\"")).starts_with("unsupported format spec"));
    }
    assert!(err("f\"{x:.101f}\"").contains("too large"));
    let ok = |s: &str| spec_of(&format!("f\"{{x:{s}}}\"")).unwrap().unwrap();
    assert_eq!(ok(".0f").precision, Some(0));
    assert_eq!(ok(".01f").precision, Some(1));
    assert_eq!(ok(">8.100f").precision, Some(100));
    assert_eq!(ok("<9.3f").width, Some(9));
    assert_eq!(ok(">8").precision, None);
    let out = lex(FileId(0), "f\"{x:>{w}}\"");
    assert_eq!(out.diagnostics.len(), 1);
    assert!(out.diagnostics[0].notes[1].contains("written in the spec"));
    assert_eq!(err("f\"{x:}\""), "empty format spec; remove the `:` @:");
    for spec in ["0", ">05", "<05", "05,", "0,"] {
        assert!(
            err(&format!("f\"{{x:{spec}}}\"")).starts_with("`0` (zero-padding) needs a width"),
            "{spec}"
        );
    }
    assert_eq!(
        err("f\"{x:99999999999999999999}\""),
        "this format spec width is too large for a 64-bit `int` @99999999999999999999"
    );
    assert_eq!(err("f\"{x!r}\""), "unsupported format spec `!r` @!r");
    assert_eq!(
        err("f\"{x=}\""),
        "`=` after a name (Python's debug form) isn't supported in f-strings @="
    );
    assert_eq!(
        err("f\"{x = }\""),
        "`=` after a name (Python's debug form) isn't supported in f-strings @= "
    );
    assert!(err("f\"{x:>4\"").contains("never closed"));
}

#[test]
fn tab_indent_reported_once() {
    let out = lex(FileId(0), "def f() -> None:\n\tx = 1\n\tpass\n");
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].span.start, 17);
    assert_eq!(out.diagnostics[0].notes.len(), 1);
}

#[test]
fn unclosed_bracket_stops_at_next_statement() {
    let src = "def f() -> int:\n    x = g(1,\n    return x\n";
    let out = lex(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].message, "`(` was never closed");
    let ks: Vec<_> = out.tokens.iter().map(|t| t.kind.clone()).collect();
    assert!(ks.contains(&T::Return), "{ks:?}");
}

#[test]
fn mismatched_dedent_reports_once() {
    let src =
        "def f() -> None:\n    x = 1\n  y = 2\n  pass\n    z = 3\ndef g() -> None:\n    pass\n";
    let out = lex(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1, "{:?}", out.diagnostics);
    let dedents = out.tokens.iter().filter(|t| t.kind == T::Dedent).count();
    let indents = out.tokens.iter().filter(|t| t.kind == T::Indent).count();
    assert_eq!(indents, dedents);
    assert_eq!(indents, 2);
}

fn doc(s: &str) -> TokenKind {
    T::DocStr(s.to_string())
}

#[test]
fn docstring_single_line() {
    assert_eq!(
        kinds("\"\"\"hi\"\"\"\n"),
        vec![doc("hi"), T::Newline, T::Eof]
    );
}

#[test]
fn docstring_multi_line_keeps_body() {
    assert_eq!(
        kinds("\"\"\"\n  a \"b\"\n\n  c\"\"\"\nx\n"),
        vec![
            doc("\n  a \"b\"\n\n  c"),
            T::Newline,
            name("x"),
            T::Newline,
            T::Eof
        ]
    );
}

#[test]
fn docstring_escape() {
    assert_eq!(kinds("\"\"\"a\\tb\\\"\"\"\"\n")[0], doc("a\tb\""));
}

#[test]
fn docstring_crlf_becomes_lf() {
    assert_eq!(kinds("\"\"\"a\r\nb\"\"\"\r\n")[0], doc("a\nb"));
}

#[test]
fn docstring_unterminated() {
    let out = lex(FileId(0), "x\n\"\"\"abc\ndef\n");
    assert_eq!(out.diagnostics.len(), 1);
    let d = &out.diagnostics[0];
    assert!(d.message.contains("missing its closing"), "{}", d.message);
    assert_eq!((d.span.start, d.span.end), (2, 5));
    assert!(out.tokens.iter().any(|t| t.kind == T::Error));
}

#[test]
fn docstring_inside_block() {
    assert_eq!(
        kinds("record P:\n    \"\"\"one\n    two\"\"\"\n    x: int\ny\n"),
        vec![
            name("record"),
            name("P"),
            T::Colon,
            T::Newline,
            T::Indent,
            doc("one\n    two"),
            T::Newline,
            name("x"),
            T::Colon,
            name("int"),
            T::Newline,
            T::Dedent,
            name("y"),
            T::Newline,
            T::Eof
        ]
    );
}
