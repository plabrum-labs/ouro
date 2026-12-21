use crate::pipeline::parser::tests::{messages, parse_ok};
use crate::pipeline::sema::checker::tests::{diags, ok, shapes, SHAPES};
use crate::pipeline::tree::{relation, v, Kind};

#[test]
fn enums() {
    let m = parse_ok(
            "enum Shape implements Eq:\n    Circle(radius: int)\n    Rect(width: int, height: int,)\n    Empty\n",
        );
    let d = v::DeclParts(&m[0]);
    assert_eq!(d.kind(), Kind::Enum);
    assert_eq!(d.name().text(), "Shape");
    assert!(relation(d).is_some());
    let names: Vec<(&str, usize, bool)> = d
        .variants()
        .items()
        .map(|v| {
            (
                v.name().text(),
                v.fields().items().len(),
                v.parens().is_some(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [("Circle", 1, true), ("Rect", 2, true), ("Empty", 0, false)]
    );
    assert!(messages("enum E[T]:\n    A\n").is_empty());
    assert_eq!(
        messages("enum E(str):\n    A = \"a\"\n"),
        ["enums with values aren't supported yet"]
    );
    assert_eq!(
        messages("enum E:\n    A(x)\n    B\n"),
        ["expected `:` and a type after the field name, as in `x: int`, found `)`"]
    );
    // `enum` is still an ordinary name elsewhere.
    parse_ok("def f(enum: int) -> int:\n    return enum\n");
}

#[test]
fn enum_declarations() {
    ok(SHAPES);
    assert_eq!(
        diags("enum E:\n    A\n    A\n"),
        ["`A` is already a case of `E`"]
    );
    assert_eq!(
        diags("enum E:\n    A(x: int, x: int)\n"),
        ["`x` is already a field of `A`"]
    );
    assert_eq!(
        diags("enum E:\n    lower\n"),
        ["the enum case `lower` must start with a capital letter"]
    );
    assert_eq!(
        diags("enum e:\n    A\n"),
        ["the type name `e` must start with a capital letter"]
    );
    assert_eq!(
        diags("record r:\n    a: int\n"),
        ["the type name `r` must start with a capital letter"]
    );
    assert_eq!(
        diags("enum E implements Eq:\n    A(x: float)\n"),
        ["`==` doesn't work on `float`"]
    );
    assert_eq!(
        diags("enum E implements Ord, Display:\n    A\n"),
        [
            "`E` implements `Ord`, so it needs a method `compare`",
            "`E` implements `Display`, so it needs a method `display`"
        ]
    );
    assert_eq!(
        diags("enum E:\n    A\n\ndef E() -> None:\n    pass\n"),
        ["`E` is already defined"]
    );
}

#[test]
fn enum_construction() {
    ok(&format!("{SHAPES}def f() -> Shape:\n    return Shape.Circle(radius=2)\n\ndef g() -> Shape:\n    return Shape.Rect(1, height=2)\n\ndef h() -> Shape | None:\n    return Shape.Empty\n"));
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape.Circle(2, 3)\n"),
        ["`Shape.Circle` takes 1 argument, but 2 were given"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape.Circle()\n"),
        ["missing argument `radius` in call to `Shape.Circle`"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape.Circle(radius=\"a\")\n"),
        ["expected `int`, found `str`"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape.Circle\n"),
        ["`Shape.Circle` has a payload, so it must be called"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape.Empty()\n"),
        ["`Shape.Empty` has no payload, so it isn't called"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape.Square\n"),
        ["`Shape` has no case `Square`"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape(1)\n"),
        ["`Shape` is an enum, so it can't be called"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Shape\n"),
        ["`Shape` is an enum, not a value"]
    );
    assert_eq!(
        shapes("def f() -> Shape:\n    return Circle(radius=1)\n"),
        ["unknown name `Circle`"]
    );
}

#[test]
fn enum_equality() {
    let src = "\
enum A implements Eq:
    X
    Y(n: int)

enum B:
    X

def f(a: A, b: B) -> bool:
    return a == A.X

def g(a: B) -> bool:
    return a == B.X
";
    assert_eq!(diags(src), ["`==` doesn't work on `B`"]);
}

#[test]
fn generic_enums() {
    let tree = "enum Tree[T]:\n    Leaf\n    Node(left: Tree[T], value: T, right: Tree[T])\n\n";
    ok(&format!("{tree}def f() -> Tree[int]:\n    return Tree.Node(left=Tree.Leaf, value=1, right=Tree.Leaf)\n"));
    assert_eq!(
        diags(&format!(
            "{tree}def f() -> None:\n    x = Tree.Leaf\n    print(1)\n"
        )),
        ["can't tell what type `T` is in this use of `Tree.Leaf`"]
    );
    ok(&format!("{tree}def size(t: Tree[int]) -> int:\n    match t:\n        case Leaf:\n            return 0\n        case Node(l, v, r):\n            return size(l) + v + size(r)\n"));
    assert_eq!(
            diags(&format!("{tree}def size(t: Tree[int]) -> int:\n    match t:\n        case Leaf:\n            return 0\n")),
            ["this `match` doesn't handle every case"]
        );
    // A user-declared generic outcome takes its type arguments from the
    // context.
    let outcome = "enum Outcome[T, E]:\n    Good(value: T)\n    Bad(error: E)\n\n";
    ok(&format!("{outcome}def f(b: bool) -> Outcome[int, str]:\n    if b:\n        return Outcome.Good(1)\n    return Outcome.Bad(\"no\")\n"));
    assert_eq!(
        diags(&format!(
            "{outcome}def f() -> Outcome[int, str]:\n    return Outcome.Good(\"a\")\n"
        )),
        ["expected `Outcome[int, str]`, found `Outcome[str, str]`"]
    );
    assert_eq!(
        diags(&format!(
            "{outcome}def f() -> int:\n    x = Outcome.Good(1)\n    return 1\n"
        )),
        ["can't tell what type `E` is in this use of `Outcome.Good`"]
    );
    assert_eq!(
            diags(&format!("{outcome}def f(r: Outcome[int, str]) -> str:\n    match r:\n        case Good(v):\n            return v\n        case Bad(e):\n            return e\n")),
            ["expected `str`, found `int`"]
        );
}
