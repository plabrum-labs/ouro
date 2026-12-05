use crate::pipeline::ast::*;
use crate::pipeline::parser::tests::*;
use crate::pipeline::sema::checker::tests::*;

#[test]
fn lambdas() {
    assert_eq!(expr_of("fn(x) => x + 1"), "(fn (x) (+ x 1))");
    assert_eq!(expr_of("fn() => 1"), "(fn () 1)");
    assert_eq!(expr_of("fn(a: int, b) => a"), "(fn (a b) a)");
    // The body extends as far as it can.
    assert_eq!(expr_of("fn(x) => a if c else b"), "(fn (x) (if c a b))");
    assert_eq!(expr_of("fn(x) => fn(y) => x"), "(fn (x) (fn (y) x))");
    assert_eq!(expr_of("f(fn(x) => x, 1)"), "(call f (fn (x) x) 1)");
    assert_eq!(
        expr_of("[fn(x) => x, fn(y) => y]"),
        "(list (fn (x) x) (fn (y) y))"
    );
    assert_eq!(
        expr_of("xs.sorted(key=fn(s) => s.n)"),
        "(call (. xs sorted) key=(fn (s) (. s n)))"
    );
    assert_eq!(expr_of("(fn(x) => x)(1)"), "(call (paren (fn (x) x)) 1)");
    // A return type before `=>`.
    let m = parse_ok("def f() -> None:\n    g = fn(x: int) -> int | None => x\n");
    let StmtKind::Let { value, .. } = &m.decls[0].body.as_ref().unwrap().stmts[0].kind else {
        panic!()
    };
    let ExprKind::Lambda(l) = &value.kind else {
        panic!()
    };
    assert!(matches!(
        l.ret.as_ref().unwrap().kind,
        TypeExprKind::Union(_)
    ));
}

#[test]
fn lambda_mistakes() {
    assert_eq!(
        messages("def f() -> None:\n    g = fn(s) -> s.total\n"),
        vec!["a lambda's body comes after `=>`, not `->`"]
    );
    assert_eq!(
        messages("def f() -> None:\n    g = fn(s) -> g(s)\n    h = 1\n"),
        vec!["a lambda's body comes after `=>`, not `->`"]
    );
    assert_eq!(
        messages("def f() -> None:\n    g = fn(x: int) -> int raises E => x\n"),
        vec!["a lambda's `raises` is inferred from its body"]
    );
    assert_eq!(
        messages("def f() -> None:\n    g = 1 + fn(x) => x\n"),
        vec!["a lambda can't be an operand here; put it in parentheses: `(fn(x) => ...)`"]
    );
    assert!(messages("def f() -> None:\n    g = fn x => x\n")[0].contains("expected `(`"));
}

#[test]
fn lambdas_take_their_types_from_the_context() {
    fns_ok("def f() -> int:\n    g: fn(int) -> int = fn(x) => x + 1\n    return g(1)\n");
    fns_ok("def twice(g: fn(int) -> int, x: int) -> int:\n    return g(g(x))\ndef f() -> int:\n    return twice(fn(x) => x * 2, 3)\n");
    fns_ok("def f() -> fn(int) -> int:\n    return fn(x) => x + 1\n");
    fns_ok("def f(xs: list[int]) -> list[int]:\n    return xs.map(fn(x) => x + 1)\n");
    // Written types, and a declared result.
    fns_ok("def f() -> int:\n    g = fn(x: int) -> int => x + 1\n    return g(1)\n");
    // A result that coerces.
    fns_ok("def f() -> int | None:\n    g = fn(x: int) -> int | None => x\n    return g(1)\n");
    assert_eq!(
        fns("def f() -> int:\n    g = fn(x) => x + 1\n    return g(1)\n"),
        ["can't tell the type of the lambda parameter `x`"]
    );
    assert_eq!(
        fns("def f() -> None:\n    g: fn(int) -> int = fn(x: str) => 1\n"),
        ["`x` is declared `str`, but this function is called with `int`"]
    );
    assert_eq!(
        fns("def f() -> None:\n    g: fn(int) -> int = fn(x, y) => x\n"),
        ["this lambda takes 2 parameters, but `fn(int) -> int` takes 1"]
    );
    assert_eq!(
        fns("def f() -> None:\n    g: int = fn(x: int) => x\n"),
        ["expected `int`, found a function"]
    );
    assert_eq!(
        fns("def f() -> None:\n    g: fn(int) -> int = fn(x) => \"a\"\n"),
        ["expected `int`, found `str`"]
    );
}

#[test]
fn lambda_parameters_follow_the_binding_rules() {
    assert_eq!(
        fns("def f(s: int) -> list[int]:\n    return [1].map(fn(s) => s)\n"),
        ["`s` is already bound"]
    );
    // `_` binds nothing, and parameters are never reported unused.
    fns_ok("def f() -> list[int]:\n    return [1, 2].map(fn(_) => 0)\n");
    fns_ok("def f() -> list[int]:\n    return [1, 2].map(fn(x) => 0)\n");
}

#[test]
fn lambdas_infer_what_they_raise() {
    fns_ok("def f(xs: list[int]) -> list[int] raises Oops:\n    return xs.map(fn(x) => boom(x))\n");
    fns_ok("def f(xs: list[int]) -> list[int] raises Oops:\n    return xs.map(boom)\n");
    // A list method raises what its callback raises: nothing here.
    fns_ok("def f(xs: list[int]) -> list[int]:\n    return xs.map(fn(x) => x + 1)\n");
    assert_eq!(
        fns("def f(xs: list[int]) -> list[int]:\n    return xs.map(boom)\n"),
        ["`xs.map` can raise `Oops`, which `f` doesn't declare"]
    );
    assert_eq!(
        fns("def f(xs: list[int]) -> list[int]:\n    return xs.map(fn(x) => boom(x))\n"),
        ["`xs.map` can raise `Oops`, which `f` doesn't declare"]
    );
    // Where a function type is expected, the lambda may raise only what it allows.
    assert_eq!(
            fns("def call(f: fn(int) -> int) -> int:\n    return f(1)\ndef g() -> int:\n    return call(fn(x) => boom(x))\n"),
            ["`boom` can raise `Oops`, which `fn(int) -> int` doesn't allow"]
        );
    fns_ok("def call(f: fn(int) -> int raises Oops) -> int raises Oops:\n    return f(1)\ndef g() -> int raises Oops:\n    return call(fn(x) => boom(x))\n");
    // Raising less is fine.
    fns_ok("def call(f: fn(int) -> int raises Oops) -> int raises Oops:\n    return f(1)\ndef g() -> int raises Oops:\n    return call(inc)\n");
    assert_eq!(
            fns("def call(f: fn(int) -> int) -> int:\n    return f(1)\ndef g() -> int:\n    return call(boom)\n"),
            ["expected `fn(int) -> int`, found `fn(int) -> int raises Oops`"]
        );
    // Calling a function value that raises.
    assert_eq!(
        fns("def call(f: fn(int) -> int raises Oops) -> int:\n    return f(1)\n"),
        ["`f` can raise `Oops`, which `call` doesn't declare"]
    );
}

#[test]
fn lambdas_at_the_top_level() {
    fns_ok("DOUBLE: fn(int) -> int = fn(x) => x * 2\ndef f() -> int:\n    return DOUBLE(2)\n");
    fns_ok("DOUBLE = fn(x: int) => x * 2\ndef f() -> int:\n    return DOUBLE(2)\n");
    // A top-level lambda may raise: the error is part of its type.
    fns_ok("BAD = fn(x: int) => boom(x)\n");
}
