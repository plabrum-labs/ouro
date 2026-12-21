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
    assert_eq!(expr_of("[a for a, _ in xs]"), "(comp a (for a,_ xs))");
    assert_eq!(expr_of("[a for (a, b) in xs]"), "(comp a (for a,b xs))");
    assert!(one("[a for a, 1 in xs]").contains("expected a name after `for`"));
    assert!(one("[a for a xs]").contains("expected `in`"));
}

#[test]
fn list_method_types() {
    let t = typed(&format!(
            "{FNS}def f(xs: list[int]) -> None:\n    a = xs.map(fn(x) => float(x))\n    b = xs.filter(fn(x) => x > 1)\n    c = xs.fold(\"\", fn(acc, x) => acc + str(x))\n    d = xs.sorted()\n    e = xs.sorted_by(fn(x) => -x)\n    g = xs.any(fn(x) => x > 1)\n    h = xs.all(fn(x) => x > 1)\n    i = xs.find(fn(x) => x > 1)\n    print(len(a) + len(b) + len(d) + len(e))\n    print(c)\n    print(g and h)\n    print(i)\n"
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
        fns(&body("ss.sorted_by(fn(s) => s)")),
        ["`sorted_by` can't order keys of type `Student`"]
    );
    assert_eq!(
        fns(&body("ss.sorted()")),
        ["`sorted()` can't order `Student` values"]
    );
    assert_eq!(
        fns(&body("xs.sort()")),
        ["a `list[int]` has no method `sort`"]
    );
    // Ordered key types.
    fns_ok("record Rank(int)\ndef f(xs: list[int]) -> None:\n    a = xs.sorted_by(fn(x) => (x, \"a\", 1.5, Rank(x)))\n    b = [Rank(1)].sorted()\n    print(len(a) + len(b))\n");
    assert_eq!(
        fns("def f(xs: list[int]) -> None:\n    a = xs.sorted_by(fn(x) => x > 1)\n    print(len(a))\n"),
        ["`sorted_by` can't order keys of type `bool`"]
    );
    assert_eq!(
        fns("def f(xs: list[int | None]) -> None:\n    a = xs.sorted()\n    print(len(a))\n"),
        ["`sorted()` can't order `int | None` values"]
    );
}

#[test]
fn sorted_takes_no_arguments_and_says_what_to_write() {
    let body = |m: &str| format!("def f(xs: list[int]) -> None:\n    r = {m}\n    print(len(r))\n");
    assert_eq!(
        diags(&body("xs.sorted(fn(x) => x)")),
        ["`sorted` takes no arguments"]
    );
    assert_eq!(
        notes(&body("xs.sorted(key=fn(x) => x)")),
        ["to order by a key, write `xs.sorted_by(fn(x) => ...)`"]
    );
    assert_eq!(
        notes(&body("xs.sorted(key=fn(x) => x, reverse=True)")),
        ["there is no `reverse=`; to sort from largest to smallest, negate a number key: `xs.sorted_by(fn(x) => -x.n)`"]
    );
}

#[test]
fn a_list_has_no_python_mutators() {
    let notes_of = |m: &str| notes(&format!("def f(xs: list[int]) -> None:\n    xs.{m}\n"));
    assert_eq!(
        notes_of("append(1)"),
        ["lists are immutable; build a new list with `xs + [x]`"]
    );
    assert_eq!(
        notes_of("reverse()"),
        ["there is no `reversed`; sort with a negated key, as in `xs.sorted_by(fn(x) => -x)`"]
    );
    assert_eq!(
        notes_of("reduce(fn(a, b) => a)"),
        ["did you mean `fold`? `xs.fold(init, fn(acc, x) => ...)`"]
    );
}

#[test]
fn a_tuple_target_takes_a_tuple_apart() {
    let t = typed("def f(p: tuple[int, str]) -> None:\n    a, b = p\n    print(a)\n    print(b)\n");
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "int");
    assert_eq!(ty("b"), "str");
}

#[test]
fn a_tuple_target_must_match_the_tuple() {
    assert_eq!(
        diags("def f(p: tuple[int, str]) -> None:\n    a, b, c = p\n    print(a)\n    print(b)\n    print(c)\n"),
        ["this binds 3 names, but the tuple has 2 parts"]
    );
    assert_eq!(
        diags("def f(p: int) -> None:\n    a, b = p\n    print(a)\n    print(b)\n"),
        ["only a tuple can be taken apart, but this is `int`"]
    );
}

#[test]
fn a_tuple_target_holds_only_names() {
    assert_eq!(
        messages("def f(p: tuple[int, int]) -> None:\n    a, 1 = p\n"),
        ["a tuple can only be taken apart into names and `_`"]
    );
}

#[test]
fn enumerate_and_zip_make_tuples_for_comprehensions() {
    let t = typed(&format!(
        "{FNS}def f(xs: list[str], ys: list[int]) -> None:\n    a = [(i, x) for i, x in enumerate(xs)]\n    b = [x + str(y) for x, y in zip(xs, ys)]\n    print(len(a) + len(b))\n"
    ));
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "list[tuple[int, str]]");
    assert_eq!(ty("b"), "list[str]");
}

#[test]
fn a_slice_of_a_list_or_string_has_its_type() {
    let t = typed("def f(xs: list[int], s: str) -> None:\n    a = xs[1:]\n    b = s[:2]\n    c = xs[0:len(xs) - 1]\n    print(len(a) + len(c))\n    print(b)\n");
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "list[int]");
    assert_eq!(ty("b"), "str");
    assert_eq!(ty("c"), "list[int]");
}

#[test]
fn a_slice_bound_cant_be_a_negative_literal() {
    assert_eq!(
        diags("def f(xs: list[int]) -> list[int]:\n    return xs[:-1]\n"),
        ["a slice bound can't be negative"]
    );
    assert_eq!(
        diags("def f(xs: list[int]) -> list[int]:\n    return xs[:\"a\"]\n"),
        ["expected `int`, found `str`"]
    );
}

#[test]
fn only_lists_and_strings_slice() {
    assert_eq!(
        diags("def f(n: int) -> int:\n    return n[1:]\n"),
        ["an `int` value can't be sliced"]
    );
}

#[test]
fn a_comprehension_goes_through_an_iterable() {
    let t = typed(
        "def f[T, C: Iterable[T]](c: C) -> None:\n    a = [x for x in c]\n    print(len(a))\n",
    );
    let i = t.res.locals.iter().position(|l| l.name == "a").unwrap();
    assert_eq!(t.local_types[i].to_string(), "list[T]");
    assert_eq!(
        diags("def f() -> None:\n    a = [x for x in 3]\n    print(len(a))\n"),
        ["a comprehension's `for` goes through a list or an `Iterable`, but this is `int`"]
    );
}

#[test]
fn a_for_over_an_iterable_calls_its_items() {
    let rust = crate::constructs::functions::tests::generated(
        "from ouro_testlib import Bag\n\ndef main() -> None:\n    xs = [x + 1 for x in Bag(values=[1, 2])]\n    print(len(xs))\n",
    );
    assert!(
        rust.contains("::std::iter::IntoIterator::into_iter(<crate::m0_ouro_testlib::r_Bag<i64> as crate::m2__core_::k_Iterable<i64>>::f_items("),
        "{rust}"
    );
}
