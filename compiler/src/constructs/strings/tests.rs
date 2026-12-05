use crate::constructs::strings::fmt::string;
use crate::driver::span::FileId;
use crate::pipeline::ast::*;
use crate::pipeline::fmt::tests::fmt;
use crate::pipeline::parser::parse;
use crate::pipeline::parser::tests::*;

#[test]
fn quotes() {
    assert_eq!(string("'abc'"), "\"abc\"");
    assert_eq!(string("'a\"b'"), "'a\"b'");
    assert_eq!(string("\"a'b\""), "\"a'b\"");
    assert_eq!(string("'it\\'s'"), "\"it's\"");
    assert_eq!(string("'\\\\'"), "\"\\\\\"");
    assert_eq!(string("'say \\\"hi\\\"'"), "'say \"hi\"'");
    assert_eq!(string("'\\x41 \\n é'"), "\"\\x41 \\n é\"");
}

#[test]
fn format_specs_are_kept_verbatim() {
    let src = "def f(n: int) -> str:\n    return f\"{n:>8,}|{ n :02}|{'Year':<4}|{n}\"\n";
    assert_eq!(fmt(src), src);
}

#[test]
fn literals_and_fstrings() {
    assert_eq!(expr_of("f\"n={n + 1}!\""), "(f \"n=\" (+ n 1) \"!\")");
    assert_eq!(expr_of("True"), "true");
    assert_eq!(expr_of("'s'"), "\"s\"");
    assert_eq!(expr_of("1.5"), "1.5");
}

#[test]
fn fstring_expression_spans_point_into_the_file() {
    let src = "def f() -> None:\n    x = f\"a{ bb + 1 }\"\n";
    let m = parse_ok(src);
    let StmtKind::Let { value, .. } = &m.decls[0].body.as_ref().unwrap().stmts[0].kind else {
        panic!()
    };
    let ExprKind::FStr(parts) = &value.kind else {
        panic!()
    };
    let FStrPart::Expr(e, _) = &parts[1] else {
        panic!()
    };
    let ExprKind::Binary { lhs, .. } = &e.kind else {
        panic!()
    };
    assert_eq!(&src[lhs.span.start..lhs.span.end], "bb");
    assert_eq!(&src[e.span.start..e.span.end], "bb + 1");
}

#[test]
fn fstring_expression_error_column() {
    let src = "def f() -> None:\n    x = f\"a{1 +}\"\n";
    let out = parse(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1);
    let d = &out.diagnostics[0];
    // Points just after `+`, inside the f-string.
    assert_eq!(d.span.start, src.find("+}").unwrap() + 1);
}
