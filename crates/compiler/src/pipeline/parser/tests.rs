use super::*;

pub(crate) fn parse_ok(src: &str) -> Vec<Node> {
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    out.tree
}

/// The statements of the body of declaration `i`.
pub(crate) fn body_of(tree: &[Node], i: usize) -> Vec<v::Stmt<'_>> {
    v::DeclParts(&tree[i]).body().unwrap().stmts().collect()
}

fn tparams(n: &Node) -> Vec<v::Tparam<'_>> {
    v::DeclParts(n).tparams().items().collect()
}

pub(crate) fn messages(src: &str) -> Vec<String> {
    parse(FileId(0), src)
        .diagnostics
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// A compact s-expression rendering of an expression, for shape tests.
fn target_text(t: v::Target) -> String {
    match t {
        v::Target::Name(n) => n.text().to_string(),
        v::Target::Discard(_) => "_".into(),
        v::Target::Hole(h) => format!("{{{}}}", h.text()),
        v::Target::Targets(ts) => ts.items().map(target_text).collect::<Vec<_>>().join(","),
    }
}

fn sexpr(e: v::Expr) -> String {
    use crate::constructs::operators::UnaryOp;
    use crate::pipeline::tree::{bool_value, float_value, int_value, unary_op};
    let all = |xs: &mut dyn Iterator<Item = v::Expr>| xs.map(sexpr).collect::<Vec<_>>().join(" ");
    match e {
        v::Expr::Int(i) => int_value(i).to_string(),
        v::Expr::Float(f) => format!("{:?}", float_value(f)),
        v::Expr::Str(s) => format!("{:?}", s.text()),
        v::Expr::Bool(b) => bool_value(b).to_string(),
        v::Expr::NoneLit(_) => "None".into(),
        v::Expr::Spread(x) => format!("(spread {})", sexpr(x.inner())),
        v::Expr::Name(n) => n.text().to_string(),
        v::Expr::Fstr(f) => {
            let ps: Vec<String> = f
                .parts()
                .map(|p| match p {
                    v::FstrPart::FstrLit(l) => format!("{:?}", l.text()),
                    v::FstrPart::FstrExpr(x) => sexpr(x.expr()),
                })
                .collect();
            format!("(f {})", ps.join(" "))
        }
        v::Expr::Call(c) => {
            let mut s = format!("(call {}", sexpr(c.func()));
            for a in c.args() {
                match a.name() {
                    Some(n) => s += &format!(" {}={}", n.text(), sexpr(a.value())),
                    None => s += &format!(" {}", sexpr(a.value())),
                }
            }
            s + ")"
        }
        v::Expr::Attr(a) => format!("(. {} {})", sexpr(a.base()), a.name().text()),
        v::Expr::Index(i) => format!("([] {} {})", sexpr(i.base()), sexpr(i.index())),
        v::Expr::Paren(p) => format!("(paren {})", sexpr(p.inner())),
        v::Expr::Unary(u) => {
            let o = match unary_op(u) {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "not",
                UnaryOp::Invert => "~",
            };
            format!("({o} {})", sexpr(u.operand()))
        }
        v::Expr::Binary(b) => {
            let op = crate::pipeline::tree::bin_op(b);
            format!("({} {} {})", op.as_str(), sexpr(b.lhs()), sexpr(b.rhs()))
        }
        v::Expr::Cond(c) => {
            format!(
                "(if {} {} {})",
                sexpr(c.cond()),
                sexpr(c.then()),
                sexpr(c.otherwise())
            )
        }
        v::Expr::List(l) => format!("(list {})", all(&mut l.items())),
        v::Expr::Slice(sl) => {
            let side = |x: Option<v::Expr>| x.map_or("_".to_string(), sexpr);
            format!(
                "(slice {} {} {})",
                sexpr(sl.base()),
                side(sl.lo()),
                side(sl.hi())
            )
        }
        v::Expr::Tuple(t) => format!("(tuple {})", all(&mut t.items())),
        v::Expr::Dict(d) => format!("(dict {})", all(&mut d.items())),
        v::Expr::Comp(_) | v::Expr::DictComp(_) => {
            let (elem, clauses): (v::Expr, Vec<v::Clause>) = match e {
                v::Expr::Comp(c) => (c.elem(), c.clauses().collect()),
                v::Expr::DictComp(c) => (c.elem(), c.clauses().collect()),
                _ => unreachable!(),
            };
            let mut s = format!("(comp {}", sexpr(elem));
            for c in clauses {
                match c {
                    v::Clause::CompFor(f) => {
                        s += &format!(" (for {} {})", target_text(f.target()), sexpr(f.iter()));
                    }
                    v::Clause::CompIf(i) => s += &format!(" (if {})", sexpr(i.cond())),
                }
            }
            s + ")"
        }
        v::Expr::Lambda(l) => {
            let ps: Vec<String> = l.params().items().map(|p| p.name()).collect();
            format!("(fn ({}) {})", ps.join(" "), sexpr(l.body()))
        }
        v::Expr::Quote(_) => "(quote)".into(),
        v::Expr::Hole(h) => format!("{{{}}}", h.text()),
        v::Expr::ErrorExpr(_) => "<error>".into(),
    }
}

pub(crate) fn expr_of(src: &str) -> String {
    let m = parse_ok(&format!("def f() -> None:\n    x = {src}\n"));
    let v::Stmt::Let(l) = body_of(&m, 0)[0] else {
        panic!()
    };
    sexpr(l.value())
}

/// The nesting limit counts statements and expressions together, and
/// catches flat chains as well as recursion. `x = ...` in `main` is two
/// levels before the expression's own nesting. Runs on a stack as large
/// as the `ouro` binary's: a debug build's parser frames are big.
#[test]
fn nesting_limit() {
    // Runs on the test harness's small default stack: `parse` provides
    // its own.
    let wrap = |e: String| format!("def main() -> None:\n    x = {e}\n");
    let parens = |n: usize| wrap(format!("{}1{}", "(".repeat(n), ")".repeat(n)));
    let chain = |n: usize| wrap(format!("1{}", " + 1".repeat(n)));
    let too_deep = vec!["this is nested too deeply".to_string()];
    assert!(messages(&parens(MAX_NESTING - 2)).is_empty());
    assert_eq!(messages(&parens(MAX_NESTING - 1)), too_deep);
    assert!(messages(&chain(MAX_NESTING - 2)).is_empty());
    assert_eq!(messages(&chain(MAX_NESTING - 1)), too_deep);
    // Far past the limit: one error, and no stack overflow.
    assert_eq!(messages(&parens(5 * MAX_NESTING)), too_deep);
    assert_eq!(messages(&chain(5 * MAX_NESTING)), too_deep);
    let mut ifs = String::from("def main() -> None:\n");
    for i in 1..=MAX_NESTING {
        ifs += &format!("{}if True:\n", " ".repeat(i));
    }
    ifs += &format!("{}pass\n", " ".repeat(MAX_NESTING + 1));
    assert_eq!(messages(&ifs), too_deep);
}

#[test]
fn smallest_int_literal() {
    assert_eq!(expr_of("-9223372036854775808"), i64::MIN.to_string());
    assert_eq!(
        expr_of("1 - -9223372036854775808"),
        "(- 1 -9223372036854775808)"
    );
    let too_large = "this integer literal is too large for a 64-bit `int`";
    assert_eq!(
        messages("def f() -> None:\n    x = 9223372036854775808\n"),
        [too_large]
    );
    assert_eq!(
        messages("def f() -> None:\n    x = 1 - 9223372036854775808\n"),
        [too_large]
    );
    // `-a ** b` is `-(a ** b)`: the minus doesn't apply to the literal.
    assert_eq!(
        messages("def f() -> None:\n    x = -9223372036854775808 ** 1\n"),
        [too_large]
    );
}

#[test]
fn statement_shapes() {
    let src = "\
def f(x: int) -> int:
    a = 1
    b: int | None = None
    _ = g()
    g()
    if x > 0:
        return 1
    elif x < 0:
        pass
    else:
        return
    return a
";
    let m = parse_ok(src);
    let stmts = body_of(&m, 0);
    assert!(
        matches!(stmts[0], v::Stmt::Let(l) if matches!(l.target(), v::Target::Name(n) if n.text() == "a") && l.ty().is_none())
    );
    assert!(matches!(stmts[1], v::Stmt::Let(l) if l.ty().is_some()));
    assert!(matches!(stmts[2], v::Stmt::Let(l) if matches!(l.target(), v::Target::Discard(_))));
    assert!(matches!(stmts[3], v::Stmt::ExprStmt(_)));
    let v::Stmt::If(i) = stmts[4] else { panic!() };
    assert_eq!(i.branches().len(), 2);
    assert!(matches!(
        i.else_body().unwrap().stmts().next().unwrap(),
        v::Stmt::Return(r) if r.value().is_none()
    ));
    assert!(matches!(stmts[5], v::Stmt::Return(r) if r.value().is_some()));
    assert_eq!(
        &src[stmts[4].span().start..stmts[4].span().end]
            .lines()
            .last()
            .unwrap()
            .trim(),
        &"return"
    );
}

#[test]
fn generic_type_syntax() {
    let m = parse_ok("def f(x: list[int | None]) -> dict[str, int]:\n    pass\n");
    let ret = v::DeclParts(&m[0]).ret().unwrap();
    assert!(matches!(ret, v::TypeExpr::TName(n) if n.args().len() == 2));
}

#[test]
fn recovery_statement_keeps_rest_of_block() {
    let src = "def f() -> int:\n    x = (1 +\n    y = 2\n    return y\n";
    let out = parse(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
    let stmts = body_of(&out.tree, 0);
    assert_eq!(stmts.len(), 3);
    // The broken binding still binds `x`, with an error value.
    assert!(matches!(stmts[0], v::Stmt::Let(l) if matches!(l.value(), v::Expr::ErrorExpr(_))));
    assert!(matches!(stmts[2], v::Stmt::Return(r) if r.value().is_some()));
}

#[test]
fn missing_colon_still_parses_body() {
    let out = parse(FileId(0), "def f() -> int\n    return 1 +\n");
    // One error for the colon, one for the body: both are real mistakes.
    assert_eq!(out.diagnostics.len(), 2, "{:#?}", out.diagnostics);
    assert!(v::DeclParts(&out.tree[0]).body().is_some());
}

#[test]
fn guiding_errors() {
    let cases = [
        (
            "def f() -> None:\n    while True:\n        pass\n",
            "`while` loops don't exist",
        ),
        (
            "def f() -> None:\n    for x in y:\n        pass\n",
            "`for` loops don't exist",
        ),
        (
            "def f() -> None:\n    x = 1\n    x += 1\n",
            "bindings are immutable; write a new name instead of `x += 1`",
        ),
        (
            "def f() -> None:\n    x = a < b < c\n",
            "comparisons can't be chained",
        ),
        (
            "def f() -> None:\n    x = lambda: 1\n",
            "`lambda` doesn't exist",
        ),
        ("class A:\n    pass\n", "`class` doesn't exist"),
        ("print(1)\n", "expected a declaration"),
        (
            "def f() -> None:\n    if x = 1:\n        pass\n",
            "use `==`",
        ),
        (
            "def f(a) -> None:\n    pass\n",
            "parameter `a` needs a type annotation",
        ),
        ("def f():\n    pass\n", "needs a return type"),
        // A missing return type and `:` is one mistake, not two.
        ("def f()\n    pass\n", "needs a return type"),
        (
            "def f() -> None:\n    g(x=1, 2)\n",
            "positional arguments must come before",
        ),
    ];
    for (src, want) in cases {
        let msgs = messages(src);
        assert_eq!(msgs.len(), 1, "{src}: {msgs:?}");
        assert!(msgs[0].contains(want), "{src}: {msgs:?}");
    }
}

#[test]
fn unexpected_indent_reports_once_and_keeps_statements() {
    let src = "def f() -> int:\n    x = 1\n        y = 2\n        z = 3\n    return x\n";
    let out = parse(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
    assert_eq!(body_of(&out.tree, 0).len(), 4);
}

#[test]
fn unclosed_paren_reports_once() {
    let src = "def f() -> int:\n    x = g(1,\n    return x\n";
    let out = parse(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
    assert_eq!(body_of(&out.tree, 0).len(), 2);
}

#[test]
fn errors_from_lexer_are_not_repeated() {
    for src in [
        "def f() -> None:\n    x = 99999999999999999999\n",
        "def f() -> None:\n    x = 1 $ 2\n",
        "def f() -> None:\n    x = \"abc\n",
        "def f() -> None:\n    x = g(1\n",
    ] {
        let msgs = messages(src);
        assert_eq!(msgs.len(), 1, "{src}: {msgs:?}");
    }
}

#[test]
fn wrapping_records_and_aliases() {
    let m = parse_ok("record InvoiceId(str)\ntype MaybeName = str | None\n");
    assert_eq!(m.len(), 2);
    let (d0, d1) = (v::DeclParts(&m[0]), v::DeclParts(&m[1]));
    assert_eq!(d0.kind(), Kind::Record);
    assert!(d0.value().is_some() && d0.members().items().len() == 0);
    assert_eq!(d1.kind(), Kind::Type);
    assert!(matches!(d1.value().unwrap(), v::TypeExpr::TUnion(_)));
    // The head words are ordinary names elsewhere, and so is `newtype`.
    parse_ok("def f(type: int) -> int:\n    record = type\n    return record\n");
    parse_ok("def f(newtype: int) -> int:\n    return newtype\n");
    // With a body of methods, properties and a relation.
    let src = "\
record Cents(int) implements Eq:
    def dollars(self) -> int:
        return self.value // 100

    property even(self) -> bool:
        return self.value % 2 == 0
";
    let m = parse_ok(src);
    let d = v::DeclParts(&m[0]);
    assert!(d.value().is_some() && crate::pipeline::tree::relation(d).is_some());
    assert_eq!(d.members().items().len(), 2);
    assert_eq!(
        messages("record A(int):\n    x: int\n    def f(self) -> int:\n        return 1\n"),
        ["`A` wraps one `int`, so it can't declare fields"]
    );
    assert_eq!(
            messages("record A(int, str)\n"),
            ["a record wraps exactly one value, as in `record InvoiceId(str)`; declare fields in its body, one per line"]
        );
    assert_eq!(
        messages("record A(id: str)\n"),
        ["a record's fields go in its body, one per line, as in `id: str`"]
    );
    assert_eq!(
        messages("newtype InvoiceId = str\nnewtype OrderId = int\n"),
        [
            "`newtype` isn't a declaration in Ouro",
            "`newtype` isn't a declaration in Ouro"
        ]
    );
}

#[test]
fn type_parameters() {
    let m = parse_ok("def f[T, U: Eq](x: T, y: U) -> T:\n    return x\n");
    let ps = tparams(&m[0]);
    let names: Vec<&str> = ps.iter().map(|p| p.name().text()).collect();
    assert_eq!(names, ["T", "U"]);
    assert!(ps[0].bound().is_none() && ps[1].bound().is_some());
    let m = parse_ok("record Page[T]:\n    items: list[T]\n");
    assert_eq!(tparams(&m[0]).len(), 1);
    let m = parse_ok("enum Result2[T, E]:\n    Ok2(value: T)\n    Err2(error: E)\n");
    assert_eq!(tparams(&m[0]).len(), 2);
    let m = parse_ok("def f[T,](x: T) -> T:\n    return x\n");
    assert_eq!(tparams(&m[0]).len(), 1);
    assert_eq!(
        messages("def f[](x: int) -> int:\n    return x\n"),
        ["expected a type parameter name, as in `[T]`, found `]`"]
    );
    let m = parse_ok("record R:\n    x: int\n    def m[T](self, y: T) -> T:\n        return y\n");
    let Some(v::Member::Decl(method)) = v::DeclParts(&m[0]).members().items().nth(1) else {
        panic!("a method")
    };
    assert_eq!(tparams(method.node()).len(), 1);
    assert_eq!(
        messages("type N[T] = int\n"),
        ["generic type declarations aren't supported yet"]
    );
}

/// A leading `.` on a continuation line inside brackets parses the same as
/// the one-line chain (the formatter relies on this to break chains).
#[test]
fn leading_dot_chain_inside_brackets() {
    let flat = expr_of("(xs.filter(f).map(g))");
    assert_eq!(expr_of("(xs\n        .filter(f)\n        .map(g))"), flat);
    assert_eq!(expr_of("(xs.filter(f)\n        .map(g))"), flat);
    // As a call argument, with an end-of-line comment between links.
    assert_eq!(
        expr_of("show(xs\n        .filter(f)  # keep\n        .map(g))"),
        expr_of("show(xs.filter(f).map(g))")
    );
}

fn deepest_programs() -> Vec<(&'static str, String)> {
    let n = super::MAX_NESTING - 2;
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
        let parsed = parse(FileId(0), &src);
        assert!(
            parsed.diagnostics.is_empty(),
            "{shape}: {:?}",
            parsed.diagnostics
        );
        // Walking the returned tree recursively on this thread is fine too.
        let _ = format!("{:?}", parsed.tree);

        let mut map = crate::driver::span::SourceMap::new();
        let id = map.add(format!("{shape}.ouro"), src.clone());
        let diags = crate::check_file(&map, id);
        assert!(diags.is_empty(), "{shape}: {diags:?}");
        assert!(
            crate::compile_file(&map, id).is_ok(),
            "{shape}: doesn't compile"
        );

        // Hover and go-to-definition at the end of the deepest line.
        let deepest = src.lines().max_by_key(|l| l.len()).unwrap();
        let line = src.lines().position(|l| l == deepest).unwrap();
        let position = serde_json::json!({ "line": line, "character": deepest.len() - 1 });
        let _ = crate::lsp::hover(&src, &position);
        let _ = crate::lsp::definition("file:///deep.ouro", &src, &position);

        let once = crate::format_source(&src).unwrap_or_else(|d| panic!("{shape}: {d:?}"));
        assert_eq!(crate::format_source(&once).as_ref(), Ok(&once), "{shape}");
    }
}

#[test]
fn a_qualified_type_says_to_import_the_name() {
    assert_eq!(
        messages("def f(m: auth.Me) -> None:\n    pass\n"),
        ["a type is written by its name: import it with `from auth import Me` and write `Me`"]
    );
}
