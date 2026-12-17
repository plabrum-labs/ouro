use crate::driver::span::FileId;
use crate::pipeline::parser::parse;
use crate::pipeline::parser::tests::*;
use crate::pipeline::sema::checker::tests::*;
use crate::pipeline::tree::{bool_value, float_value, int_value, v};

/// A compact rendering of a pattern, for shape tests.
fn pat(p: v::Pattern) -> String {
    let all = |ps: &mut dyn Iterator<Item = v::Pattern>| ps.map(pat).collect::<Vec<_>>().join(" ");
    match p {
        v::Pattern::PWild(_) => "_".into(),
        v::Pattern::PBind(b) => format!("bind:{}", b.name().text()),
        v::Pattern::PLit(l) => match l.value() {
            v::Literal::Int(i) => int_value(i).to_string(),
            v::Literal::Str(x) => format!("{:?}", x.text()),
            v::Literal::Bool(b) => bool_value(b).to_string(),
            v::Literal::Float(f) => float_value(f).to_string(),
        },
        v::Pattern::PNone(_) => "None".into(),
        v::Pattern::PCtor(c) => match c.args() {
            None => c.name().text().to_string(),
            Some(args) => {
                let args: Vec<String> = args
                    .items()
                    .map(|a| match a.name() {
                        Some(n) => format!("{}={}", n.text(), pat(a.pattern())),
                        None => pat(a.pattern()),
                    })
                    .collect();
                format!("{}({})", c.name().text(), args.join(", "))
            }
        },
        v::Pattern::POr(o) => format!("(or {})", all(&mut o.alts())),
        v::Pattern::PAs(a) => format!("(as {} {})", pat(a.pattern()), a.name().text()),
        v::Pattern::PParen(x) => format!("[{}]", pat(x.inner())),
        v::Pattern::PTuple(t) => format!("(tuple {})", all(&mut t.items())),
        v::Pattern::PList(l) => {
            let mut parts: Vec<String> = l.items().items().map(pat).collect();
            if let Some(r) = l.rest() {
                parts.push(format!("*{}", r.name().map_or("_", |n| n.text())));
            }
            format!("list[{}]", parts.join(" "))
        }
        v::Pattern::PError(_) => "<error>".into(),
    }
}

/// The cases of the `match` that starts the first declaration's body.
fn cases(tree: &[ouro_rt::syntax::Node]) -> Vec<v::Case<'_>> {
    let v::Stmt::Match(m) = body_of(tree, 0)[0] else {
        panic!("not a match");
    };
    m.arms()
        .map(|a| match a {
            v::Arm::Case(c) => c,
            v::Arm::Hole(_) => panic!("a hole"),
        })
        .collect()
}

fn arms_of(src: &str) -> Vec<(String, bool)> {
    let m = parse_ok(src);
    cases(&m)
        .iter()
        .map(|a| (pat(a.pattern()), a.guard().is_some()))
        .collect()
}

#[test]
fn match_statements_and_patterns() {
    let src = "\
def f(x: int) -> int:
    match x:
        case 0 | 1:
            return 1
        case -5:
            return 2
        case Circle(r, w=_) as c:
            return 3
        case Rect(width=Point(x=0, y=y), label=\"a\") if y > 1:
            return 4
        case (None | True) as b:
            return 5
        case other:
            return 6
        case (a, [b, *rest]):
            return 7
        case [*_]:
            return 8
";
    assert_eq!(
        arms_of(src),
        [
            ("(or 0 1)".to_string(), false),
            ("-5".to_string(), false),
            ("(as Circle(bind:r, w=_) c)".to_string(), false),
            (
                "Rect(width=Point(x=0, y=bind:y), label=\"a\")".to_string(),
                true
            ),
            ("(as [(or None true)] b)".to_string(), false),
            ("bind:other".to_string(), false),
            ("(tuple bind:a list[bind:b *rest])".to_string(), false),
            ("list[*_]".to_string(), false),
        ]
    );
}

#[test]
fn match_and_case_are_ordinary_names() {
    parse_ok("def f(match: int, case: int) -> int:\n    x = match + case\n    match = x\n    return match\n");
}

#[test]
fn match_errors() {
    assert_eq!(
        messages("def f(x: int) -> int:\n    match x\n        case 1:\n            return 1\n"),
        ["expected `:` after the `match` subject"]
    );
    assert_eq!(
        messages("def f(x: int) -> int:\n    match x:\n        return 1\n"),
        ["expected `case` here: a `match` contains only `case` arms"]
    );
    assert_eq!(
            messages("def f(x: int) -> int:\n    match x:\n        case Shape.Circle(r):\n            return r\n"),
            ["patterns name cases without the enum: write `Circle`"]
        );
    assert_eq!(
        messages(
            "def f(x: int) -> int:\n    match x:\n        case [*a, 1]:\n            return 1\n"
        ),
        ["the `*` item must come last in a list pattern"]
    );
    assert_eq!(
        messages("def f(x: int) -> int:\n    match x:\n        case ():\n            return 1\n"),
        ["tuple patterns need at least one element"]
    );
    assert_eq!(
            messages("def f(x: int) -> int:\n    match x:\n        case Foo(a=1, 2):\n            return 1\n"),
            ["positional patterns must come before named ones"]
        );
    // The arm after a broken one is still parsed.
    let out = parse(
            FileId(0),
            "def f(x: int) -> int:\n    match x:\n        case 1 |:\n            return 1\n        case _:\n            return 2\n",
        );
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(cases(&out.tree).len(), 2);
}

#[test]
fn match_exhaustiveness() {
    ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Circle(r):\n            return r\n        case Rect(w, h):\n            return w * h\n        case Empty:\n            return 0\n"));
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r):\n            return r\n        case Empty:\n            return 0\n"),
            ["this `match` doesn't handle every case"]
        );
    // A wildcard handles the rest.
    ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Circle(r):\n            return r\n        case _:\n            return 0\n"));
    // Nested patterns: `Rect(1, _)` alone isn't enough.
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(1, _):\n            return 1\n        case Circle(_) | Empty:\n            return 0\n"),
            ["this `match` doesn't handle every case"]
        );
    // Guards might fail.
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r) if r > 0:\n            return r\n        case Rect(_, _) | Empty:\n            return 0\n"),
            ["this `match` doesn't handle every case"]
        );
    // Bool and int.
    assert_eq!(
        diags("def f(b: bool) -> int:\n    match b:\n        case True:\n            return 1\n"),
        ["this `match` doesn't handle every case"]
    );
    ok("def f(b: bool) -> int:\n    match b:\n        case True:\n            return 1\n        case False:\n            return 0\n");
    assert_eq!(
        diags("def f(n: int) -> int:\n    match n:\n        case 1:\n            return 1\n"),
        ["this `match` doesn't handle every case"]
    );
}

#[test]
fn match_reachability() {
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case _:\n            return 0\n        case Empty:\n            return 1\n"),
            ["this case can never match"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case Empty:\n            return 1\n        case _:\n            return 2\n"),
            ["this case can never match"]
        );
    // After a guarded arm the same pattern is still reachable.
    ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Circle(r) if r > 1:\n            return 1\n        case Circle(_):\n            return 2\n        case _:\n            return 3\n"));
    // An or-pattern with one live alternative is fine.
    ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case Empty | Circle(_):\n            return 1\n        case Rect(_, _):\n            return 2\n"));
}

#[test]
fn match_optionals() {
    let head = "record R:\n    a: int\n\n";
    ok(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case None:\n            return 0\n        case x:\n            return x.a\n"));
    // The binding is an `R` only after `None` is handled.
    assert_eq!(
            diags(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case x:\n            return x.a\n        case None:\n            return 0\n")),
            ["`x` might be `None`", "this case can never match"]
        );
    assert_eq!(
            diags(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case R(a=1):\n            return 1\n        case None:\n            return 0\n")),
            ["this `match` doesn't handle every case"]
        );
    assert_eq!(
            diags("def f(n: int) -> int:\n    match n:\n        case None:\n            return 0\n        case _:\n            return 1\n"),
            ["this value is never `None`: it is `int`"]
        );
    // The scrutinee path is narrowed inside a non-`None` arm.
    ok(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case None:\n            return 0\n        case _:\n            return r.a\n"));
}

#[test]
fn pattern_errors() {
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Triangle:\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape` has no case `Triangle`"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle:\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Circle` has a payload, so its pattern needs parentheses"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(1):\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Rect` has 2 fields, but this pattern has 1"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(1, 2, 3):\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Rect` has 2 fields, but this pattern has more"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(depth=1):\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Rect` has no field named `depth`"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case 1:\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is an `int`, but the value being matched is `Shape`"]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r) | Rect(r, _):\n            return r\n        case Empty:\n            return 1\n"),
            [] as [&str; 0]
        );
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r) | Empty:\n            return 0\n        case _:\n            return 1\n"),
            ["every alternative of an or-pattern must bind the same names"]
        );
    assert_eq!(
            diags("def f(x: float) -> int:\n    match x:\n        case 1.0:\n            return 0\n        case _:\n            return 1\n"),
            ["a `float` can't be used as a pattern"]
        );
    // A binding can't reuse a name that is already visible.
    assert_eq!(
        diags("def f(n: int) -> int:\n    match n:\n        case n:\n            return 0\n"),
        ["`n` is already bound"]
    );
}

#[test]
fn pattern_bindings_have_types() {
    let src = format!("{SHAPES}def f(s: Shape) -> str:\n    match s:\n        case Circle(r):\n            return r\n        case _:\n            return \"x\"\n");
    assert_eq!(diags(&src), ["expected `str`, found `int`"]);
    // `as` binds the matched value; on an optional, the `T`.
    let src = format!("{SHAPES}def f(s: Shape) -> Shape:\n    match s:\n        case Rect(_, _) as r:\n            return r\n        case _:\n            return s\n");
    ok(&src);
}

#[test]
fn match_flow() {
    // Every arm returns: the function returns on every path, and code
    // after the `match` is unreachable.
    ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case _:\n            return 1\n"));
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case _:\n            return 1\n    return 2\n"),
            ["unreachable code"]
        );
    // One arm that falls through: a `return` is missing.
    assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            pass\n        case _:\n            return 1\n"),
            ["missing `return`: `f` must return `int` on every path"]
        );
    // ...but not in a function that returns `None`.
    ok(&format!("{SHAPES}def f(s: Shape) -> None:\n    match s:\n        case Empty:\n            pass\n        case _:\n            return\n"));
}

#[test]
fn list_and_tuple_patterns() {
    ok("def f(xs: list[int]) -> int:\n    match xs:\n        case []:\n            return 0\n        case [x, *rest]:\n            return x + f(rest)\n");
    ok("def f(xs: list[int]) -> int:\n    match xs:\n        case [] | [_]:\n            return 0\n        case [_, _, *_]:\n            return 1\n");
    assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case []:\n            return 0\n        case [_]:\n            return 1\n"),
            ["this `match` doesn't handle every case"]
        );
    assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case [*_]:\n            return 0\n        case []:\n            return 1\n"),
            ["this case can never match"]
        );
    assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case [\"a\"]:\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is a `str`, but the value being matched is `int`"]
        );
    assert_eq!(
            diags("def f(n: int) -> int:\n    match n:\n        case [1]:\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is a list, but the value being matched is `int`"]
        );
    ok("def f(p: tuple[bool, bool]) -> int:\n    match p:\n        case (True, _):\n            return 0\n        case (False, b):\n            return 1 if b else 2\n");
    assert_eq!(
            diags("def f(p: tuple[bool, bool]) -> int:\n    match p:\n        case (True, _):\n            return 0\n        case (False, True):\n            return 1\n"),
            ["this `match` doesn't handle every case"]
        );
    assert_eq!(
            diags("def f(p: tuple[int, int]) -> int:\n    match p:\n        case (a, b, c):\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is a tuple of 3, but the value being matched is `tuple[int, int]`"]
        );
    // The rest binds a list of the element type.
    assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case [x, *rest]:\n            return rest\n        case _:\n            return 0\n"),
            ["expected `int`, found `list[int]`"]
        );
}

const UNION_SHAPES: &str =
    "record Circle:\n    r: float\n\n\nrecord Square:\n    side: float\n\n\n";

#[test]
fn a_union_of_records_is_matched_by_its_members() {
    ok(&format!("{UNION_SHAPES}def f(s: Circle | Square) -> float:\n    match s:\n        case Circle(r=r):\n            return r\n        case Square as q:\n            return q.side\n"));
}

#[test]
fn a_union_match_must_cover_every_member() {
    let d = diags(&format!("{UNION_SHAPES}def f(s: Circle | Square) -> float:\n    match s:\n        case Circle(r=r):\n            return r\n"));
    assert_eq!(d, ["this `match` doesn't handle every case"]);
}

#[test]
fn a_union_has_no_fields_and_takes_one_type_besides_records_and_enums() {
    assert_eq!(
        diags(&format!(
            "{UNION_SHAPES}def f(s: Circle | Square) -> float:\n    return s.r\n"
        )),
        ["a `Circle | Square` has no field `r`"]
    );
    assert_eq!(
        diags("def f(n: int | str) -> None:\n    pass\n"),
        ["a union holds at most one type that isn't a record or enum, but this one has `int` and `str`"]
    );
    ok(&format!(
        "{UNION_SHAPES}def f(s: Circle | int | Square | None) -> None:\n    pass\n"
    ));
}

#[test]
fn a_member_widens_to_its_union() {
    ok(&format!(
        "{UNION_SHAPES}def f(c: Circle) -> Circle | Square | None:\n    return c\n"
    ));
}

#[test]
fn a_capture_after_cases_on_a_union_binds_the_members_left() {
    let shapes = format!("{UNION_SHAPES}def f(d: int | Circle) -> str:\n    match d:\n        case Circle as c:\n            return \"c\"\n        case x:\n            return x\n");
    assert_eq!(diags(&shapes), ["expected `str`, found `int`"]);
    let optional = format!("{UNION_SHAPES}def f(d: Circle | Square | None) -> str:\n    match d:\n        case Circle as c:\n            return \"c\"\n        case x:\n            return x\n");
    assert_eq!(diags(&optional), ["expected `str`, found `Square | None`"]);
}
