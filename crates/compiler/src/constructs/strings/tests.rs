use crate::constructs::strings::fmt::string;
use crate::driver::span::FileId;
use crate::pipeline::fmt::tests::fmt;
use crate::pipeline::parser::parse;
use crate::pipeline::parser::tests::*;
use crate::pipeline::sema::checker::tests::{diags, ok, typed};
use crate::pipeline::tree::v;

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
    let v::Stmt::Let(x) = body_of(&m, 0)[0] else {
        panic!()
    };
    let v::Expr::Fstr(f) = x.value() else {
        panic!()
    };
    let Some(v::FstrPart::FstrExpr(part)) = f.parts().nth(1) else {
        panic!()
    };
    let e = part.expr();
    let v::Expr::Binary(b) = e else { panic!() };
    let lhs = b.lhs().span();
    assert_eq!(&src[lhs.start..lhs.end], "bb");
    assert_eq!(&src[e.span().start..e.span().end], "bb + 1");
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

#[test]
fn str_methods_take_and_give_the_types_of_their_signatures() {
    let t = typed("def f(s: str) -> None:\n    a = s.split(\",\")\n    b = \", \".join(a)\n    c = s.strip().upper().replace(\"a\", \"b\").removeprefix(\"x\").removesuffix(\"y\")\n    d = s.chars()\n    e = s.find(\"x\")\n    print(b)\n    print(c)\n    print(len(d))\n    print(e)\n    print(len(a))\n");
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "list[str]");
    assert_eq!(ty("b"), "str");
    assert_eq!(ty("c"), "str");
    assert_eq!(ty("d"), "list[str]");
    assert_eq!(ty("e"), "int | None");
}

#[test]
fn str_method_arguments_are_checked() {
    assert_eq!(
        diags("def f(s: str) -> str:\n    return s.replace(\"a\")\n"),
        ["`replace` takes 2 arguments, but 1 was given"]
    );
    assert_eq!(
        diags("def f(xs: list[int]) -> str:\n    return \",\".join(xs)\n"),
        ["`join` needs a `list[str]`, found `list[int]`"]
    );
    assert_eq!(
        diags("def f(s: str) -> list[str]:\n    return s.split(\"\")\n"),
        ["`split` needs a non-empty separator"]
    );
}

#[test]
fn the_free_string_functions_name_their_methods() {
    let notes = |src: &str| {
        let out = crate::pipeline::parser::parse(crate::driver::span::FileId(0), src);
        let (_, d) = crate::pipeline::sema::analyze(&out.tree, src, &[]);
        d.into_iter().flat_map(|d| d.notes).collect::<Vec<_>>()
    };
    assert_eq!(
        notes("def f(s: str) -> list[str]:\n    return split(s, \",\")\n"),
        ["`split` is a `str` method: `s.split(sep)`"]
    );
    assert_eq!(
        notes("def f(xs: list[str]) -> str:\n    return join(xs, \",\")\n"),
        ["`join` is a method of the separator: `\", \".join(parts)`"]
    );
}

#[test]
fn find_says_it_returns_none_not_minus_one() {
    assert_eq!(
        diags("def f(s: str) -> bool:\n    return s.find(\"a\") == -1\n"),
        ["`find` never returns -1"]
    );
    assert_eq!(
        diags("def f(s: str) -> bool:\n    return s.find(\"a\") >= 0\n"),
        ["`s.find(\"a\")` might be `None`"]
    );
}

#[test]
fn str_implements_show() {
    ok("record P implements Show:\n    name: str\n\n\ndef shown[T: Show](x: T) -> str:\n    return x.show()\n\n\ndef f(p: P) -> str:\n    return \"ab\".show() + shown(\"cd\") + p.show()\n");
}
