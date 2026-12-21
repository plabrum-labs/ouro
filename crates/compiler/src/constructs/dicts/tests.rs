use crate::pipeline::parser::tests::*;
use crate::pipeline::sema::checker::tests::*;

#[test]
fn dict_literals_and_comprehensions_parse() {
    assert_eq!(expr_of("{}"), "(dict )");
    assert_eq!(
        expr_of("{\"a\": 1, \"b\": 2,}"),
        "(dict (tuple \"a\" 1) (tuple \"b\" 2))"
    );
    assert_eq!(
        expr_of("{k: v for k, v in d.items() if v}"),
        "(comp (tuple k v) (for k,v (call (. d items))) (if v))"
    );
}

#[test]
fn dict_types() {
    let t = typed(
        "def f(d: dict[str, int]) -> None:\n    a = d[\"x\"]\n    b = d.get(\"x\")\n    c = d.set(\"y\", 2) | {\"z\": 3}\n    e = d.keys()\n    g = d.items()\n    h = {k: float(v) for k, v in g}\n    i = {1: \"a\"}\n    j = \"x\" in d\n    k = len(d)\n    print(len(e) + k)\n    print(a)\n    print(b)\n    print(len(c) + len(h) + len(i))\n    print(j)\n",
    );
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "int | None");
    assert_eq!(ty("b"), "int | None");
    assert_eq!(ty("c"), "dict[str, int]");
    assert_eq!(ty("e"), "list[str]");
    assert_eq!(ty("g"), "list[tuple[str, int]]");
    assert_eq!(ty("h"), "dict[str, float]");
    assert_eq!(ty("i"), "dict[int, str]");
}

#[test]
fn an_empty_dict_takes_its_type_from_the_context() {
    ok("def f() -> dict[str, int]:\n    return {}\n");
    assert_eq!(
        diags("def f() -> None:\n    d = {}\n    print(len(d))\n"),
        ["this empty dict needs a type"]
    );
}

#[test]
fn dict_keys_must_be_eq() {
    assert_eq!(
        diags("def f() -> None:\n    d = {1.5: 1}\n    print(len(d))\n"),
        ["dict keys must be `Eq`, but `float` isn't"]
    );
    assert_eq!(
        diags(
            "record P:\n    x: int\n\n\ndef f(d: dict[P, int], p: P) -> None:\n    print(d[p])\n"
        ),
        ["dict keys must be `Eq`, but `P` isn't"]
    );
}

#[test]
fn a_dict_literal_has_one_value_type() {
    assert_eq!(
        diags("def f() -> None:\n    d = {\"a\": 1, \"b\": \"x\"}\n    print(len(d))\n"),
        ["a dict's values must have one type, but this dict mixes `int` and `str`"]
    );
}

#[test]
fn mutating_methods_say_what_to_write() {
    let d = diags("def f(d: dict[str, int]) -> None:\n    _ = d.update(d)\n");
    assert_eq!(d, ["a `dict[str, int]` has no method `update`"]);
}

#[test]
fn get_takes_no_default() {
    assert_eq!(
        diags("def f(d: dict[str, int]) -> None:\n    _ = d.get(\"a\", 0)\n"),
        ["`get` takes 1 argument, but 2 were given"]
    );
}

#[test]
fn merging_and_membership_need_eq_keys() {
    assert_eq!(
        diags("record P:\n    x: int\n\n\ndef f(a: dict[P, int], p: P) -> None:\n    _ = a | a\n    _ = p in a\n"),
        [
            "dict keys must be `Eq`, but `P` isn't",
            "dict keys must be `Eq`, but `P` isn't"
        ]
    );
}

#[test]
fn a_generic_function_infers_the_parameters_of_a_dict() {
    let t = typed(
        "def vals[K: Eq, V](d: dict[K, V]) -> list[V]:\n    return d.values()\n\n\ndef f(d: dict[str, int]) -> None:\n    a = vals(d)\n    b = [k for k in d]\n    print(len(a) + len(b))\n",
    );
    let ty = |name: &str| {
        let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
        t.local_types[i].to_string()
    };
    assert_eq!(ty("a"), "list[int]");
    assert_eq!(ty("b"), "list[str]");
}

#[test]
fn iterating_a_dict_goes_through_its_iterable_hook_not_its_items_method() {
    let rust = crate::constructs::lending::tests::generated(
        "def main() -> None:\n    d = {\"a\": 1}\n    print(len([k for k in d]))\n",
    );
    assert!(
        rust.contains("as crate::m2__core_::k_Iterable<::ouro_rt::Str>>::f_items(v_d.clone())"),
        "{rust}"
    );
}
