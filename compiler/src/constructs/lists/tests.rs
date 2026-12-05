use crate::pipeline::parser::tests::*;
use crate::pipeline::sema::checker::tests::*;

#[test]
fn lists_tuples_and_comprehensions() {
    assert_eq!(expr_of("[]"), "(list )");
    assert_eq!(expr_of("[1, 2,]"), "(list 1 2)");
    assert_eq!(expr_of("(1, \"a\")"), "(tuple 1 \"a\")");
    assert_eq!(expr_of("(1, 2,)"), "(tuple 1 2)");
    assert_eq!(expr_of("(1)"), "(paren 1)");
    assert_eq!(
        expr_of("[f(x, y) for x in xs for y in ys if p(x)]"),
        "(comp (call f x y) (for x xs) (for y ys) (if (call p x)))"
    );
    // The iterable and the condition are `or` expressions.
    assert_eq!(
        expr_of("[a if c else b for _ in xs if c or d]"),
        "(comp (if c a b) (for _ xs) (if (or c d)))"
    );
    assert_eq!(expr_of("xs[0] + [1][0]"), "(+ ([] xs 0) ([] (list 1) 0))");
    let one = |src: &str| {
        let m = messages(&format!("def f() -> None:\n    x = {src}\n"));
        assert_eq!(m.len(), 1, "{src}: {m:?}");
        m[0].clone()
    };
    assert!(one("(1,)").contains("at least two elements"));
    assert!(one("()").contains("empty tuple"));
    assert!(one("[a, b for a in xs]").contains("expected `,` or `]`"));
    assert!(one("[(a, b) for a, b in xs]").contains("binds one name"));
    assert!(one("[a for a xs]").contains("expected `in`"));
}

#[test]
fn list_method_types() {
    let t = typed(&format!(
            "{FNS}def f(xs: list[int]) -> None:\n    a = xs.map(fn(x) => float(x))\n    b = xs.filter(fn(x) => x > 1)\n    c = xs.fold(\"\", fn(acc, x) => acc + str(x))\n    d = xs.sorted()\n    e = xs.sorted(key=fn(x) => -x)\n    g = xs.any(fn(x) => x > 1)\n    h = xs.all(fn(x) => x > 1)\n    i = xs.find(fn(x) => x > 1)\n    print(len(a) + len(b) + len(d) + len(e))\n    print(c)\n    print(g and h)\n    print(i)\n"
        ));
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "list[float]");
    assert_eq!(ty("b"), "list[int]");
    assert_eq!(ty("c"), "str");
    assert_eq!(ty("d"), "list[int]");
    assert_eq!(ty("e"), "list[int]");
    assert_eq!(ty("g"), "bool");
    assert_eq!(ty("h"), "bool");
    assert_eq!(ty("i"), "int | None");
}

#[test]
fn list_method_errors() {
    let body = |m: &str| {
        format!("def f(xs: list[int], ss: list[Student]) -> None:\n    r = {m}\n    print(r)\n")
    };
    assert_eq!(
        fns(&body("xs.filter(fn(x) => x + 1)")),
        [
            "expected `bool`, found `int`",
            "a `list[int]` value can't be printed"
        ]
    );
    assert_eq!(
        fns(&body("ss.sorted(key=fn(s) => s)")),
        ["`sorted` can't order keys of type `Student`"]
    );
    assert_eq!(
        fns(&body("xs.sorted(fn(x) => x)")),
        ["`sorted` takes its key by name: `xs.sorted(key=...)`"]
    );
    assert_eq!(
        fns(&body("xs.sorted(key=fn(x) => x, reverse=True)")),
        ["`sorted` has no parameter named `reverse`"]
    );
    assert_eq!(
        fns(&body("ss.sorted()")),
        ["`sorted()` can't order `Student` values; pass `key=`"]
    );
    assert_eq!(
        fns(&body("xs.sort()")),
        ["a `list[int]` has no method `sort`"]
    );
    assert_eq!(
        fns(&body("xs.fold(fn(a, x) => a)")),
        ["`fold` takes 2 arguments (a starting value and a function), but 1 was given"]
    );
    assert_eq!(
        fns(&body("xs.map(3)")),
        ["`map` takes a function, but this is `int`"]
    );
    assert_eq!(
        fns(&body("xs.map(Student.average)")),
        ["`map` calls this function with a `int`, but it takes a `Student`"]
    );
    // Ordered key types.
    fns_ok("record Rank(int)\ndef f(xs: list[int]) -> None:\n    a = xs.sorted(key=fn(x) => (x, \"a\", 1.5, Rank(x)))\n    print(len(a))\n");
    assert_eq!(
            fns("def f(xs: list[int]) -> None:\n    a = xs.sorted(key=fn(x) => x > 1)\n    print(len(a))\n"),
            ["`sorted` can't order keys of type `bool`"]
        );
    assert_eq!(
        fns("def f(xs: list[int | None]) -> None:\n    a = xs.sorted()\n    print(len(a))\n"),
        ["`sorted()` can't order `int | None` values; pass `key=`"]
    );
}
