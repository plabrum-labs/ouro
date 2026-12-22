use crate::driver::span::FileId;
use crate::pipeline::fmt::tests::fmt;
use crate::pipeline::parser::parse;
use crate::pipeline::parser::tests::{expr_of, messages, parse_ok};
use crate::pipeline::sema::checker::tests::{diags, fns, fns_ok, notes, ok};
use crate::pipeline::tree::{params, relation, v, Kind};

#[test]
fn function_types() {
    // The result is a full type: `| None` belongs to it.
    let m = parse_ok("def f() -> fn(int) -> int | None:\n    pass\n");
    let t = v::DeclParts(&m[0]).ret().unwrap();
    let v::TypeExpr::TFn(f) = t else {
        panic!("{t:?}")
    };
    assert_eq!(f.params().items().len(), 1);
    assert!(matches!(f.ret(), v::TypeExpr::TUnion(_)));
    assert!(f.raises().is_none());
    // `raises` belongs to the nearest `fn`.
    let m = parse_ok("def f() -> fn() -> int raises E:\n    pass\n");
    let d = v::DeclParts(&m[0]);
    assert!(d.raises().is_none());
    assert!(matches!(d.ret().unwrap(), v::TypeExpr::TFn(f) if f.raises().is_some()));
    // Parentheses make it the def's own.
    let m = parse_ok("def f() -> (fn() -> int) raises E:\n    pass\n");
    let d = v::DeclParts(&m[0]);
    assert!(d.raises().is_some());
    assert!(matches!(d.ret().unwrap(), v::TypeExpr::TParen(_)));
    // An optional function.
    let m = parse_ok("def f() -> (fn(int) -> int) | None:\n    pass\n");
    let t = v::DeclParts(&m[0]).ret().unwrap();
    let v::TypeExpr::TUnion(u) = t else {
        panic!("{t:?}")
    };
    assert!(matches!(
        u.members().next().unwrap(),
        v::TypeExpr::TParen(_)
    ));
    assert!(messages("def f(g: fn(int)) -> None:\n    pass\n")[0]
        .starts_with("expected `->` and a result type after `fn(...)`"));
}

#[test]
fn postfix_and_calls() {
    assert_eq!(
        expr_of("f(1, x=2)(3).g[0]"),
        "([] (. (call (call f 1 x=2) 3) g) 0)"
    );
    assert_eq!(expr_of("f(\n        1,\n        2,\n    )"), "(call f 1 2)");
    assert_eq!(expr_of("-x.y"), "(- (. x y))");
}

#[test]
fn decl_shape() {
    let m = parse_ok(
        "def add(a: int, b: int | None) -> int:\n    return a\n\ndef main() -> None:\n    pass\n",
    );
    assert_eq!(m.len(), 2);
    let d = v::DeclParts(&m[0]);
    assert_eq!(d.kind(), Kind::Def);
    assert_eq!(d.name().text(), "add");
    let ps = params(d).unwrap();
    assert_eq!(ps.len(), 2);
    assert!(matches!(ps[1].ty().unwrap(), v::TypeExpr::TUnion(u) if u.members().len() == 2));
    assert!(matches!(d.ret().unwrap(), v::TypeExpr::TName(n) if n.name().text() == "int"));
    assert!(d.tparams().items().len() == 0 && relation(d).is_none() && d.broken().is_none());
    assert!(matches!(
        v::DeclParts(&m[1]).ret().unwrap(),
        v::TypeExpr::TNone(_)
    ));
}

#[test]
fn recovery_two_functions() {
    let src = "def f() -> int:\n    return 1 +\n\ndef g(a int) -> int:\n    return a\n\ndef h() -> None:\n    pass\n";
    let out = parse(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 2, "{:#?}", out.diagnostics);
    let names: Vec<_> = out
        .tree
        .iter()
        .map(|d| v::DeclParts(d).name().text())
        .collect();
    assert_eq!(names, vec!["f", "g", "h"]);
    assert!(v::DeclParts(&out.tree[1]).broken().is_some());
    assert!(v::DeclParts(&out.tree[2]).body().is_some());
}

#[test]
fn self_needs_a_type_outside_records() {
    assert_eq!(
        messages("def f(self) -> int:\n    return 1\n"),
        ["parameter `self` needs a type annotation, as in `self: int`"]
    );
}

#[test]
fn calls() {
    let src = "def g(a: int, b: str) -> None:\n    pass\n\ndef f() -> None:\n";
    let call = |c: &str| diags(&format!("{src}    {c}\n"));
    assert!(call("g(1, \"x\")").is_empty());
    assert!(call("g(b=\"x\", a=1)").is_empty());
    assert!(call("g(1, b=\"x\")").is_empty());
    assert_eq!(call("g(1)"), ["missing argument `b` in call to `g`"]);
    assert_eq!(
        call("g()"),
        ["missing arguments `a` and `b` in call to `g`"]
    );
    assert_eq!(
        call("g(1, \"x\", 3)"),
        ["`g` takes 2 arguments, but 3 were given"]
    );
    assert_eq!(call("g(1, a=2, b=\"x\")"), ["argument `a` is given twice"]);
    assert_eq!(call("g(1, c=\"x\")"), ["`g` has no parameter named `c`"]);
    assert_eq!(
        call("g(\"x\", 1)"),
        ["expected `int`, found `str`", "expected `str`, found `int`"]
    );
    assert_eq!(
        call("g(1, b=\"x\", 2)"),
        ["positional arguments must come before keyword arguments"]
    );
    assert_eq!(call("print(None)"), ["a `None` value can't be printed"]);
}

#[test]
fn main_signature() {
    ok("def main() -> None:\n    pass\n");
    ok("def helper() -> int:\n    return 1\n");
    assert_eq!(
        diags("def main() -> int:\n    return 0\n"),
        ["`main` must be declared as `def main() -> None`"]
    );
    assert_eq!(
        diags("def main(n: int) -> None:\n    pass\n"),
        ["`main` must be declared as `def main() -> None`"]
    );
}

#[test]
fn generic_functions() {
    ok("def id[T](x: T) -> T:\n    return x\n\ndef f() -> int:\n    return id(1)\n");
    ok("def id[T](x: T) -> T:\n    return x\n\ndef f() -> str:\n    return id(\"a\")\n");
    ok("def first[T](xs: list[T], d: T) -> T:\n    return d\n\ndef f() -> int:\n    return first([], 3)\n");
    // The result has the instantiated type.
    assert_eq!(
        diags("def id[T](x: T) -> T:\n    return x\n\ndef f() -> str:\n    return id(1)\n"),
        ["expected `str`, found `int`"]
    );
    // Distinct types stay distinct.
    assert_eq!(
            diags("record A(str)\nrecord B(str)\n\ndef same[T](a: T, b: T) -> bool:\n    return True\n\ndef f() -> bool:\n    return same(A(\"x\"), B(\"y\"))\n"),
            ["expected `A`, found `B`"]
        );
    // Widening to an optional is still inference by subtyping.
    ok("def same[T](a: T, b: T) -> T:\n    return a\n\ndef f(x: int | None) -> int | None:\n    return same(x, 1)\n");
    assert_eq!(
            diags("def same[T](a: T, b: T) -> T:\n    return a\n\ndef f() -> int:\n    return same(1, \"a\")\n"),
            ["expected `int`, found `str`"]
        );
    assert_eq!(
        diags("def dup[T, T](a: T) -> T:\n    return a\n"),
        ["the type parameter `T` is declared twice"]
    );
}

#[test]
fn generic_bounds() {
    ok("def eq[T: Eq](a: T, b: T) -> bool:\n    return a == b\n\ndef f() -> bool:\n    return eq(1, 2)\n");
    assert_eq!(
        diags("def eq[T](a: T, b: T) -> bool:\n    return a == b\n"),
        ["`==` doesn't work on `T`"]
    );
    assert_eq!(
            diags("def eq[T: Eq](a: T, b: T) -> bool:\n    return a == b\n\ndef f() -> bool:\n    return eq(1.5, 2.5)\n"),
            ["`float` can't be used for `T`, which must be `Eq`"]
        );
    assert_eq!(
        diags("def eq[T: Hash](a: T) -> T:\n    return a\n"),
        ["the only bounds that exist are `Eq`, `Ord` and contracts for types"]
    );
    // A record that isn't `Eq` doesn't satisfy `Eq`, an `Eq` one does.
    let decls = "record A:\n    n: int\n\nrecord B implements Eq:\n    n: int\n\ndef eq[T: Eq](a: T, b: T) -> bool:\n    return a == b\n\n";
    assert_eq!(
        diags(&format!(
            "{decls}def f() -> bool:\n    return eq(A(n=1), A(n=2))\n"
        )),
        ["`A` can't be used for `T`, which must be `Eq`"]
    );
    ok(&format!(
        "{decls}def f() -> bool:\n    return eq(B(n=1), B(n=2))\n"
    ));
}

#[test]
fn ord_bound() {
    let big =
        "def big[T: Ord](a: T, b: T) -> T:\n    if a >= b:\n        return a\n    return b\n\n";
    ok(&format!(
        "{big}def f() -> None:\n    print(big(1, 2))\n    print(big(1.5, 2.5))\n    print(big(\"a\", \"b\"))\n"
    ));
    ok(&format!(
        "{big}def f(a: Date, b: Date, c: DateTime, d: DateTime) -> None:\n    print(big(a, b))\n    print(big(c, d))\n"
    ));
    ok("def lt[T: Ord](a: T, b: T) -> bool:\n    return a < b and a <= b and b > a and b >= a\n");
    ok("def show[T: Ord](a: T, b: T | None) -> str:\n    print(a)\n    print(b)\n    return f\"{a} {b} {str(a)}\"\n");
    assert_eq!(
        diags("def eq[T: Ord](a: T, b: T) -> bool:\n    return a == b\n"),
        ["`==` doesn't work on `T`"]
    );
    assert_eq!(
        diags("def eq[T](a: T, b: T) -> bool:\n    return a < b\n"),
        ["`<` doesn't work on `T`"]
    );
    let decls = "record Id(int)\n\nrecord A:\n    n: int\n\nenum E:\n    X\n    Y\n\n";
    for arg in [
        "Id(1), Id(2)",
        "(1, 2), (3, 4)",
        "(Id(1), \"a\"), (Id(2), \"b\")",
    ] {
        ok(&format!(
            "{decls}{big}def f() -> None:\n    _ = big({arg})\n"
        ));
    }
    for (arg, t) in [
        ("A(n=1), A(n=2)", "A"),
        ("E.X, E.Y", "E"),
        ("True, False", "bool"),
        ("(1, A(n=1)), (2, A(n=2))", "tuple[int, A]"),
    ] {
        let d = diags(&format!(
            "{decls}{big}def f() -> None:\n    _ = big({arg})\n"
        ));
        assert_eq!(
            d.first().map(String::as_str),
            Some(&*format!("`big` can't order `{t}` values")),
            "{arg}"
        );
    }
    // A record or enum parameter can't have a bound at all.
    assert_eq!(
        diags("record P[T: Ord]:\n    x: T\n"),
        ["a type parameter of a record or enum can't have a bound"]
    );
}

#[test]
fn a_record_or_enum_that_implements_ord_orders() {
    let p = "record P implements Ord, Display:\n    n: int\n\n    def compare(self, other: P) -> int:\n        return self.n - other.n\n\n    def display(self) -> str:\n        return \"p\"\n\nenum E implements Ord, Display:\n    X\n\n    def compare(self, other: E) -> int:\n        return 0\n\n    def display(self) -> str:\n        return \"e\"\n\n";
    ok(&format!(
        "{p}def f(a: P, b: P, xs: list[P]) -> bool:\n    _ = xs.sorted()\n    _ = max(xs)\n    _ = xs.sorted_by(fn(x) => (x, 1))\n    return a < b and a >= b\n"
    ));
    ok(&format!(
        "{p}def f(xs: list[E]) -> list[E]:\n    return xs.sorted()\n"
    ));
    assert_eq!(
        diags("record Q:\n    n: int\n\ndef f(a: Q, b: Q, xs: list[Q]) -> bool:\n    _ = max(xs)\n    return a < b\n"),
        ["`max` can't order `Q` values", "`<` doesn't work on `Q`"]
    );
}

#[test]
fn functions_and_methods_are_values() {
    fns_ok("def f(xs: list[Student]) -> list[float]:\n    return xs.map(Student.average)\n");
    fns_ok("def f() -> list[int]:\n    return [1].map(inc)\n");
    fns_ok("def f() -> fn(int) -> int:\n    return inc\n");
    assert_eq!(
        fns("def f() -> None:\n    g = first\n"),
        ["can't tell what type `T` is in this use of `first`"]
    );
    let d = fns("def f(s: Student) -> None:\n    g = s.average\n");
    assert_eq!(d, ["`average` is a method; call it with `s.average(...)`"]);
}

#[test]
fn function_values_are_called_by_position() {
    fns_ok("def f(g: fn(int) -> int) -> int:\n    return g(1)\n");
    fns_ok("def adder(n: int) -> fn(int) -> int:\n    return fn(x) => x + n\ndef f() -> int:\n    return adder(1)(2)\n");
    fns_ok("record R:\n    check: fn(int) -> bool\ndef f(r: R) -> bool:\n    return r.check(1)\n");
    fns_ok("def f(g: (fn(int) -> int) | None) -> int:\n    if g is not None:\n        return g(1)\n    return 0\n");
    assert_eq!(
        fns("def f(g: fn(int) -> int) -> int:\n    return g(1, 2)\n"),
        ["`g` takes 1 argument, but 2 were given"]
    );
    assert_eq!(
        fns("def f(g: fn(int) -> int) -> int:\n    return g(x=1)\n"),
        ["this function type has no parameter names"]
    );
    assert_eq!(
        fns("def f(g: fn(int) -> int) -> int:\n    return g(\"a\")\n"),
        ["expected `int`, found `str`"]
    );
    assert_eq!(
        fns("def f(g: (fn(int) -> int) | None) -> int:\n    return g(1)\n"),
        ["`g` might be `None`"]
    );
    assert_eq!(
        fns("def f(n: int) -> int:\n    return n(1)\n"),
        ["`n` is `int`, not a function"]
    );
}

#[test]
fn function_values_are_not_eq() {
    assert_eq!(
        fns("def f() -> bool:\n    return inc == inc\n"),
        ["`==` doesn't work on `fn(int) -> int`"]
    );
    assert_eq!(
        fns("def f() -> bool:\n    return inc in [inc]\n"),
        ["`in` needs an `Eq` element type, but `list[fn(int) -> int]` isn't `Eq`"]
    );
    assert_eq!(
        fns("def f() -> None:\n    print(inc)\n"),
        ["a `fn(int) -> int` value can't be printed"]
    );
}

#[test]
fn generic_functions_take_function_arguments() {
    let g = "def apply_all[T, U](xs: list[T], g: fn(T) -> U) -> list[U]:\n    return xs.map(g)\ndef try_all[E](xs: list[int], g: fn(int) -> int raises E) -> list[int] raises E:\n    return xs.map(g)\n";
    // The lambda's parameter type comes from the other argument.
    fns_ok(&format!(
        "{g}def f() -> list[str]:\n    return apply_all([1, 2], fn(x) => str(x))\n"
    ));
    // `E` is `None` for a callback that raises nothing, so no `raises`.
    fns_ok(&format!(
        "{g}def f() -> list[int]:\n    return try_all([1], fn(x) => x + 1)\n"
    ));
    fns_ok(&format!(
        "{g}def f() -> list[int] raises Oops:\n    return try_all([1], boom)\n"
    ));
    assert_eq!(
        fns(&format!(
            "{g}def f() -> list[int]:\n    return try_all([1], boom)\n"
        )),
        ["`try_all` can raise `Oops`, which `f` doesn't declare"]
    );
    // Nothing determines `T`.
    assert_eq!(
        fns(&format!(
            "{g}def f() -> None:\n    a = apply_all([], fn(x) => 1)\n    print(len(a))\n"
        )),
        ["can't tell the type of the lambda parameter `x`"]
    );
}

#[test]
fn simple_function() {
    let src = "def  f( a:int,b : str )->int :\n  x=a+1\n  return x\n";
    assert_eq!(
        fmt(src),
        "def f(a: int, b: str) -> int:\n    x = a + 1\n    return x\n"
    );
}

pub(crate) fn generated(src: &str) -> String {
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let text = src.to_string();
    let read = |p: &Path| -> Result<String, String> {
        if p == Path::new("/proj/main.ouro") {
            Ok(text.clone())
        } else {
            Err("missing".to_string())
        }
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    assert!(
        a.diagnostics.iter().all(|d| !d.is_error()),
        "{:?}",
        a.diagnostics
    );
    crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map)
}

#[test]
fn a_call_may_leave_out_a_parameter_with_a_default() {
    fns_ok("def pad(s: str, width: int = 5, fill: str = \"-\") -> str:\n    return s + fill + str(width)\n\ndef f() -> str:\n    return pad(\"x\") + pad(\"x\", fill=\"+\") + pad(\"x\", 2)\n");
    assert_eq!(
        fns("def pad(s: str, width: int = 5) -> str:\n    return s\n\ndef f() -> str:\n    return pad()\n"),
        ["missing argument `s` in call to `pad`"]
    );
}

#[test]
fn a_default_is_checked_against_the_parameters_type() {
    assert_eq!(
        fns("def f(a: int = \"x\") -> int:\n    return a\n"),
        ["expected `int`, found `str`"]
    );
}

#[test]
fn a_default_cant_use_the_parameters() {
    assert_eq!(
        fns("def f(a: int, b: int = a) -> int:\n    return b\n"),
        ["unknown name `a`"]
    );
}

#[test]
fn a_default_cant_raise() {
    assert_eq!(
        fns("def f(a: int = boom(1)) -> int:\n    return a\n"),
        ["a default can't call `boom`, which can raise `Oops`"]
    );
}

#[test]
fn a_parameter_after_a_default_needs_one_too() {
    assert_eq!(
        fns("def f(a: int = 1, b: int) -> int:\n    return a\n"),
        ["parameter `b` has no default but follows one that has"]
    );
}

#[test]
fn a_default_cant_have_a_generic_type() {
    assert_eq!(
        fns("def f[T](xs: list[T] = []) -> int:\n    return 1\n"),
        ["`xs` has a default, but its type `list[T]` mentions a type parameter"]
    );
}

#[test]
fn the_caller_evaluates_an_omitted_default() {
    let rust = generated(
        "def f(a: int, b: int = 20 + 1) -> int:\n    return a + b\n\n\ndef main() -> None:\n    print(f(1))\n",
    );
    assert!(
        rust.contains("f_f((1i64), crate::m2__core_::r_int::f_add((20i64), (1i64), "),
        "{rust}"
    );
}

#[test]
fn a_method_without_self_is_called_on_its_record() {
    fns_ok("record Id(int):\n    def unsaved() -> Id:\n        return Id(0)\n\ndef f() -> Id:\n    return Id.unsaved()\n");
    assert_eq!(
        fns("record R:\n    a: int\n\n    def n() -> int:\n        return 1\n\ndef f(r: R) -> int:\n    return r.n()\n"),
        ["`n` takes no `self`, so it can't be called on a value"]
    );
    assert_eq!(
        fns("record R:\n    a: int\n\n    property p() -> int:\n        return 1\n"),
        ["a property's first parameter must be `self`"]
    );
}

#[test]
fn a_generic_method_infers_its_type_parameters() {
    let m = "record R:\n    a: int\n\n    def pick[T](self, xs: list[T], fallback: T) -> T:\n        return fallback\n\n";
    fns_ok(&format!(
        "{m}def f(r: R) -> str:\n    return r.pick([\"a\"], \"b\")\n"
    ));
    assert_eq!(
        fns(&format!(
            "{m}def f(r: R) -> str:\n    return r.pick([\"a\"], 1)\n"
        )),
        ["expected `str`, found `int`"]
    );
}

#[test]
fn defaults_print_after_the_type() {
    assert_eq!(
        fmt("def f(a:int=1,b : str=\"x\")->int:\n    return a\n"),
        "def f(a: int = 1, b: str = \"x\") -> int:\n    return a\n"
    );
}

#[test]
fn a_function_type_names_its_parameters_and_defaults() {
    fns_ok("def f(g: fn(a: int, sep: str = ...) -> str) -> str:\n    return g(1) + g(a=2, sep=\"-\") + g(sep=\"+\", a=3)\n");
    assert_eq!(
        fns("def f(g: fn(a: int, sep: str = ...) -> str) -> str:\n    return g(b=1)\n"),
        ["`g` has no parameter named `b`"]
    );
    assert_eq!(
        fns("def f(g: fn(a: int, sep: str = ...) -> str) -> str:\n    return g(sep=\"x\")\n"),
        ["`g` takes 2 arguments, but 1 was given"]
    );
    assert_eq!(
        fns("def f(g: fn(a: int) -> str) -> str:\n    return g(1, a=2)\n"),
        ["`a` is given twice"]
    );
}

#[test]
fn a_named_function_value_keeps_its_names_and_defaults() {
    let src = "def join(parts: list[str], sep: str = \", \") -> str:\n    return sep.join(parts)\n";
    fns_ok(&format!(
        "{src}def f() -> str:\n    g = join\n    return g([\"a\"], sep=\"-\") + g([\"b\"])\n"
    ));
    fns_ok(&format!("{src}def run(g: fn(parts: list[str], sep: str = ...) -> str) -> str:\n    return g([\"a\"])\ndef f() -> str:\n    return run(join)\n"));
    fns_ok(&format!("{src}def run(g: fn(list[str], str) -> str) -> str:\n    return g([\"a\"], \"x\")\ndef f() -> str:\n    return run(join)\n"));
    assert_eq!(
        fns(&format!("{src}def run(g: fn(parts: list[str], sep: str = ...) -> str) -> str:\n    return g([\"a\"])\ndef f() -> str:\n    return run(fn(p, s) => s)\n")),
        ["expected `fn(parts: list[str], sep: str = ...) -> str`, found `fn(list[str], str) -> str`"]
    );
    assert_eq!(
        fns("def one(x: int) -> int:\n    return x\ndef run(g: fn(x: int, y: int = ...) -> int) -> int:\n    return g(1)\ndef f() -> int:\n    return run(one)\n"),
        ["expected `fn(x: int, y: int = ...) -> int`, found `fn(int) -> int`"]
    );
}

#[test]
fn a_generic_function_is_instantiated_by_the_type_it_is_passed_to() {
    let src = "def twice[T](x: T) -> list[T]:\n    return [x, x]\n";
    fns_ok(&format!("{src}def run(g: fn(int) -> list[int]) -> int:\n    return len(g(1))\ndef f() -> int:\n    return run(twice)\n"));
    fns_ok(&format!(
        "{src}def f() -> int:\n    g: fn(str) -> list[str] = twice\n    return len(g(\"a\"))\n"
    ));
    assert_eq!(
        fns(&format!("{src}def f() -> None:\n    g = twice\n")),
        ["can't tell what type `T` is in this use of `twice`"]
    );
}

const FAILURE: &str = "record Failure:\n    why: str\n\n\ndef first[T](d: T | Failure) -> T:\n    return first(d)\n\n\n";

#[test]
fn a_union_with_a_type_parameter_binds_it_to_the_members_left_over() {
    assert_eq!(
        diags(&format!(
            "{FAILURE}def f(d: int | None | Failure) -> None:\n    s: str = first(d)\n"
        )),
        ["expected `str`, found `int | None`"]
    );
    assert_eq!(
        diags(&format!(
            "{FAILURE}def f(d: int) -> None:\n    s: str = first(d)\n"
        )),
        ["expected `str`, found `int`"]
    );
}

#[test]
fn an_instance_that_holds_a_union_member_twice_is_rejected() {
    assert_eq!(
        diags(&format!(
            "{FAILURE}def f(d: Failure | int) -> None:\n    _ = first(d)\n    _ = wrap(Failure(why=\"x\"))\n\n\ndef wrap[T](x: T) -> T | Failure:\n    return x\n"
        )),
        ["`wrap` can't be used with `T` = `Failure`"]
    );
}

#[test]
fn print_takes_one_value() {
    let src = "def f(a: int, b: str) -> None:\n    print(a, b)\n";
    assert_eq!(fns(src), ["`print` takes 1 argument, but 2 were given"]);
    assert_eq!(
        notes(src),
        ["`print` takes one value; to print several, build the text: `print(f\"{a} {b}\")`"]
    );
    assert_eq!(
        fns("def f(a: int) -> None:\n    print(a, end=\"\")\n"),
        ["`print(...)` doesn't take keyword arguments"]
    );
}

#[test]
fn max_and_min_take_a_list() {
    let src = "def f(a: int, b: int) -> int:\n    return max(a, b)\n";
    assert_eq!(fns(src), ["`max` takes 1 argument, but 2 were given"]);
    assert_eq!(
        notes(src),
        ["`max` takes one list: write `max([a, b])` (it returns `T | None`, since a list can be empty), or `a if a >= b else b`"]
    );
    let src = "def f(a: int) -> None:\n    print(min(a, 2, 3))\n";
    assert_eq!(
        notes(src),
        ["`min` takes one list: write `min([a, 2, 3])` (it returns `T | None`, since a list can be empty)"]
    );
}

#[test]
fn range_has_no_step_or_keywords() {
    let src = "def f() -> list[int]:\n    return range(0, 10, 2)\n";
    assert_eq!(
        fns(src),
        ["`range` takes 1 or 2 arguments, but 3 were given"]
    );
    assert_eq!(
        notes(src),
        ["a step isn't supported; build the list with a comprehension, as in `[i * 2 for i in range(n)]`"]
    );
    assert_eq!(
        fns("def f() -> list[int]:\n    return range(start=1, stop=3)\n"),
        ["`range(...)` doesn't take keyword arguments"]
    );
}

#[test]
fn len_of_an_optional_might_be_none() {
    let src = "def f(s: str | None) -> int:\n    return len(s)\n";
    assert_eq!(fns(src), ["`s` might be `None`"]);
}

#[test]
fn sum_works_on_numbers() {
    assert_eq!(
        fns("def f(xs: list[str]) -> str:\n    return sum(xs)\n"),
        ["`sum` works on `list[int]` and `list[float]`, not `list[str]`"]
    );
}

#[test]
fn a_function_of_an_imported_module_is_called_by_its_qualified_name() {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let src = "import math\n\n\ndef main() -> None:\n    print(math.exp(0.0))\n";
    let texts = HashMap::from([(main.clone(), src.to_string())]);
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| texts.get(p).cloned().ok_or_else(|| "missing".to_string());
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    assert!(a.diagnostics.iter().all(|d| !d.is_error()));
    let rust = crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map);
    assert!(rust.contains("f_exp("), "{rust}");
}

#[test]
fn a_generic_parameter_that_is_not_optional_rejects_an_optional_argument() {
    assert_eq!(
        fns("def f(xs: list[int] | None) -> int:\n    return sum(xs)\n"),
        ["`xs` might be `None`"]
    );
}

const TYPE_PARAM: &str = "contract C:\n    def name(self) -> str\n\n    def label() -> str\n\nrecord A implements C:\n    n: int\n\n    def name(self) -> str:\n        return \"a\"\n\n    def label() -> str:\n        return \"A\"\n\nrecord B:\n    n: int\n\ndef make[T: C](t: type[T], n: int) -> T:\n    return T(n=n)\n\n";

#[test]
fn a_type_argument_fixes_the_type_parameter() {
    ok(&format!(
        "{TYPE_PARAM}def f() -> A:\n    return make(A, 1)\n"
    ));
    assert_eq!(
        diags(&format!(
            "{TYPE_PARAM}def f() -> B:\n    return make(A, 1)\n"
        )),
        ["expected `B`, found `A`"]
    );
}

#[test]
fn a_type_that_misses_the_bound_is_rejected() {
    assert_eq!(
        diags(&format!(
            "{TYPE_PARAM}def f() -> B:\n    return make(B, 1)\n"
        )),
        ["`B` can't be used for `T`, which must implement `C`"]
    );
}

#[test]
fn a_value_for_a_type_parameter_is_rejected() {
    assert_eq!(
        diags(&format!(
            "{TYPE_PARAM}def f(a: A) -> A:\n    return make(a, 1)\n"
        )),
        ["`make` takes a type for `t`, not a value: write the type's name"]
    );
}

#[test]
fn a_type_parameter_is_not_a_value() {
    let src = "def f[T](t: type[T]) -> None:\n    x = t\n    print(1)\n";
    assert_eq!(diags(src), ["`t` is a type, not a value"]);
    // It may be passed on to another `type[...]` parameter.
    ok("def g[T](t: type[T]) -> None:\n    print(1)\n\ndef f[T](t: type[T]) -> None:\n    return g(t)\n");
}

#[test]
fn type_of_is_only_a_parameter_type() {
    assert_eq!(
        diags("record A:\n    n: int\n\ndef f(a: A) -> type[A]:\n    return a\n"),
        ["`type[...]` is only allowed as a parameter type"]
    );
    assert_eq!(
        diags("def f[T](t: type[T]) -> None:\n    x: type[T] = 1\n    print(1)\n"),
        ["`type[...]` is only allowed as a parameter type"]
    );
}
