use crate::driver::span::FileId;
use crate::pipeline::parser::parse;

/// A source that uses every construct, for tests that walk the whole tree.
pub(crate) const EVERY_CONSTRUCT: &str = r#"
record P implements Eq, Show:
    """A point."""
    private x: int
    tags: list[str] = []
        """Its tags."""

    def f(self, n: int) -> str | None raises ValueError:
        y = [a * 2 for a in [n, -n, *self.tags] if a > 0]
        d = {k: v for k, v in pairs}
        e = {"a": 1, "b": (2, 3)}
        match n:
            case 0 | 1 | -2 | 1.5 | "s" | True:
                return f"{self.x:>5} {y[0]} {z:,.2f} {w:08}"
            case Some(v=[first, *rest]) as s:
                pass
            case Pair(a, (b, _)) | Other() | None | [*_]:
                pass
            case _ if n > 2:
                pass
        with open_it() as h:
            raise ValueError(message="no") if n > 3 else None
        try:
            q = y[1:] + y[:2] + y[1:2]
        except Problem[int](code=c) if c > 1:
            raise
        except:
            pass
        r = lookup(n) except err:
            return None
        s, _ = (not ok, ~n)
        if a is None:
            pass
        elif b is not None:
            pass
        else:
            return (fn(q, t: int) -> int => q)("s")
        return None

    property size(self) -> int: ...

enum Shape[T: Eq] implements Eq:
    Circle(radius: int)
    Nothing()
    Empty

    def next(self) -> Shape[T]:
        return self

private type Handler = fn(int, name: str = ...) -> (int | None) lends raises E

LIMIT: int = 10
private RATE = 3

contract Greeter[T](derive=greet_derive):
    id: str

    def name(subject: T) -> str

    def greeting(subject: T) -> str:
        return Self.name(subject)

module Friendly implements Greeter[Person]:
    id = "friendly"

    def name(subject: Person) -> str:
        return subject.first

posting Rule(Invoice):
    id = "rule"

    def entries(invoice):
        return []

[T: Describe] T | None implements Describe:
    def describe(self) -> str:
        return "none"

extern def connect_at(path: str) -> Database

def opener(id: int) -> Conn lends:
    r = yield Conn(id=id)
    _ = yield r

def later[T](x: T) -> list[T]: ...

field_names point_fields on Point
screen home(path="home"):
    label = "Home"
action posts.delete(id: int) -> None raises E:
    pass

macro shapes(use: Use) -> Syntax:
    a = quote: {x} + f({..args}, k={v})
    b = quote: key={v}
    c = quote:
        case Some(v):
            pass
    d = quote:
        x = {y}
        {..rest}
        match x:
            {..arms}
            case {p}:
                pass
    return quote:
        {"limit"} = 3
        record {use.name} implements {..cs}:
            {"id"}: {t} = 0

            property {use.name}(self) -> {t}:
                return self.id

            {..ms}

            def f(self, {..ps}, {p}: int, k: int = 1) -> None:
                g({..kw}, {n}={v})
        record Id({base})
        {rec}
"#;

#[test]
fn every_construct_survives_a_trip_through_the_tree() {
    let out = parse(FileId(0), EVERY_CONSTRUCT);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    for d in &out.module.decls {
        let node = super::lower::decl(d);
        if let Err(e) = ouro_rt::syntax::validate(&node) {
            panic!("{}: {} at {:?}", d.name.name, e.message, e.node.span);
        }
        assert_eq!(&super::lift::decl(&node), d);
    }
}
