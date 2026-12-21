use super::*;
use crate::driver::span::SourceMap;

fn analysis(src: &str) -> Analysis {
    let mut map = SourceMap::new();
    let f = map.add("t.ouro", src);
    crate::analyze(&map, f)
}

/// Hover text at the `n`th occurrence (0-based) of `needle`, with the
/// cursor `off` bytes into it.
fn hover_at(src: &str, needle: &str, n: usize, off: usize) -> Option<String> {
    let a = analysis(src);
    let pos = src.match_indices(needle).nth(n).unwrap().0 + off;
    at(&a, FileId(0), pos).and_then(|f| f.hover)
}

/// The text of the line the definition of the `n`th `needle` is on, and
/// the definition's own text.
fn def_at(src: &str, needle: &str, n: usize) -> Option<(usize, String)> {
    let a = analysis(src);
    let pos = src.match_indices(needle).nth(n).unwrap().0;
    let d = at(&a, FileId(0), pos)?.definition?;
    Some((d.start, src[d.start..d.end].to_string()))
}

const SRC: &str = "\
def lookup(key: str, fallback: int | None) -> int | None:
    found: int | None = fallback
    if found is not None:
        return found + 1
    return found

def main() -> None:
    result = lookup(\"a\", fallback=3)
    print(f\"{result}\")
    print(1)
";

#[test]
fn hover_shows_types_in_ouro_syntax() {
    // A parameter at its binding and at a use.
    assert_eq!(
        hover_at(SRC, "fallback", 0, 0).as_deref(),
        Some("fallback: int | None")
    );
    assert_eq!(
        hover_at(SRC, "fallback", 1, 3).as_deref(),
        Some("fallback: int | None")
    );
    // A local at its binding; cursor just past the end still counts.
    assert_eq!(
        hover_at(SRC, "found", 0, 5).as_deref(),
        Some("found: int | None")
    );
    // A narrowed use shows the narrowed type; outside the branch, not.
    assert_eq!(hover_at(SRC, "found", 2, 0).as_deref(), Some("found: int"));
    assert_eq!(
        hover_at(SRC, "found", 3, 0).as_deref(),
        Some("found: int | None")
    );
    // A function, at its definition and at a call.
    let sig = "def lookup(key: str, fallback: int | None) -> int | None";
    assert_eq!(hover_at(SRC, "lookup", 0, 1).as_deref(), Some(sig));
    assert_eq!(hover_at(SRC, "lookup", 1, 0).as_deref(), Some(sig));
    // A keyword argument shows its parameter.
    assert_eq!(
        hover_at(SRC, "fallback=", 0, 0).as_deref(),
        Some("fallback: int | None")
    );
    // An inferred local, used inside an f-string.
    assert_eq!(
        hover_at(SRC, "result", 1, 0).as_deref(),
        Some("result: int | None")
    );
}

#[test]
fn hover_on_nothing_interesting_is_empty() {
    let a = analysis(SRC);
    // A literal, a keyword, whitespace.
    for (needle, off) in [("(1)", 1), ("return", 0), ("    print(1)", 1)] {
        let pos = SRC.find(needle).unwrap() + off;
        assert_eq!(
            at(&a, FileId(0), pos).and_then(|f| f.hover),
            None,
            "{needle}"
        );
    }
    // A function of `core`: its signature, and where it is defined.
    let f = at(&a, FileId(0), SRC.find("print").unwrap()).unwrap();
    assert_eq!(f.hover.as_deref(), Some("def print(x: str) -> None"));
    assert_eq!(
        f.definition.map(|d| d.file),
        Some(crate::driver::source::CORE_FILE)
    );
}

#[test]
fn definition_jumps_to_bindings_and_declarations() {
    let param = SRC.find("fallback").unwrap();
    assert_eq!(def_at(SRC, "fallback", 1), Some((param, "fallback".into())));
    let local = SRC.find("found").unwrap();
    assert_eq!(def_at(SRC, "found", 2), Some((local, "found".into())));
    let func = SRC.find("lookup").unwrap();
    assert_eq!(def_at(SRC, "lookup", 1), Some((func, "lookup".into())));
    // A keyword argument goes to the parameter.
    assert_eq!(
        def_at(SRC, "fallback=", 0),
        Some((param, "fallback".into()))
    );
    let result = SRC.find("result").unwrap();
    assert_eq!(def_at(SRC, "result", 1), Some((result, "result".into())));
}

#[test]
fn hover_on_comprehension_names_shows_their_element_types() {
    let src = "\
def f(words: list[str], counts: list[int | None]) -> list[tuple[str, int]]:
    return [(w, c) for w in words for c in counts if c is not None]
";
    // At the binding: the element type of the list it goes through.
    assert_eq!(hover_at(src, "w in", 0, 0).as_deref(), Some("w: str"));
    assert_eq!(
        hover_at(src, "c in", 0, 0).as_deref(),
        Some("c: int | None")
    );
    // At a use: narrowed by the `if` clause before it.
    assert_eq!(hover_at(src, "(w, c)", 0, 4).as_deref(), Some("c: int"));
    assert_eq!(
        hover_at(src, "c is", 0, 0).as_deref(),
        Some("c: int | None")
    );
    // Go-to-definition goes to the `for`.
    let bound = src.find("c in").unwrap();
    let a = analysis(src);
    let use_pos = src.find("(w, c)").unwrap() + 4;
    assert_eq!(
        at(&a, FileId(0), use_pos)
            .unwrap()
            .definition
            .unwrap()
            .start,
        bound
    );
    // The parameter's type, in Ouro syntax.
    assert_eq!(
        hover_at(src, "f(", 0, 0).as_deref(),
        Some("def f(words: list[str], counts: list[int | None]) -> list[tuple[str, int]]")
    );
}

#[test]
fn locals_in_sibling_branches_go_to_their_own_binding() {
    let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
        return y
    else:
        y = 2
        return y
";
    let first = src.find("y = 1").unwrap();
    let second = src.find("y = 2").unwrap();
    let pos = |n| src.match_indices("return y").nth(n).unwrap().0 + 7;
    let a = analysis(src);
    assert_eq!(
        at(&a, FileId(0), pos(0)).unwrap().definition.unwrap().start,
        first
    );
    assert_eq!(
        at(&a, FileId(0), pos(1)).unwrap().definition.unwrap().start,
        second
    );
}

#[test]
fn works_with_a_syntax_error_in_another_function() {
    let src = "\
def broken(x: int) -> int:
    return x +

def scale(amount: int, factor: int) -> int:
    total = amount * factor
    return total

def main() -> None:
    print(scale(2, factor=3))
";
    let a = analysis(src);
    assert!(a.diagnostics.iter().any(|d| d.is_error()));
    assert_eq!(
        hover_at(src, "amount", 1, 0).as_deref(),
        Some("amount: int")
    );
    assert_eq!(hover_at(src, "total", 1, 0).as_deref(), Some("total: int"));
    assert_eq!(
        hover_at(src, "scale", 1, 0).as_deref(),
        Some("def scale(amount: int, factor: int) -> int")
    );
    let total = src.find("total").unwrap();
    assert_eq!(def_at(src, "total", 1), Some((total, "total".into())));
    let factor = src.find("factor").unwrap();
    assert_eq!(def_at(src, "factor=", 0), Some((factor, "factor".into())));
    let scale = src.find("scale").unwrap();
    assert_eq!(def_at(src, "scale", 1), Some((scale, "scale".into())));
    // The broken function's parameter is still known at its binding.
    assert_eq!(hover_at(src, "x: int", 0, 0).as_deref(), Some("x: int"));
}

const RECORDS: &str = "\
record InvoiceId(str)
type Cents = int

record Invoice implements Eq:
    id: InvoiceId
    total: Cents
    note: str | None = None

    property doubled(self) -> int:
        return self.total * 2

    def with_total(self, total: int) -> Invoice:
        return replace(self, total=total)

def main() -> None:
    inv = Invoice(id=InvoiceId(\"a\"), total=3)
    print(inv.total, inv.doubled, inv.with_total(total=4).id.value)
";

#[test]
fn hover_on_records_fields_and_types() {
    let h = |needle, n, off| hover_at(RECORDS, needle, n, off);
    // A field access shows the field's type (aliases expanded).
    assert_eq!(h("inv.total", 0, 4).as_deref(), Some("total: int"));
    assert_eq!(h("self.total", 0, 5).as_deref(), Some("total: int"));
    // A field at its declaration, and a constructor keyword.
    assert_eq!(h("note: str", 0, 0).as_deref(), Some("note: str | None"));
    assert_eq!(h("total=3", 0, 0).as_deref(), Some("total: int"));
    // A property and a method.
    assert_eq!(
        h("inv.doubled", 0, 4).as_deref(),
        Some("property doubled(self) -> int")
    );
    assert_eq!(
        h("with_total(total", 0, 0).as_deref(),
        Some("def with_total(self, total: int) -> Invoice")
    );
    // A method's keyword argument shows its parameter.
    assert_eq!(h("total=4", 0, 0).as_deref(), Some("total: int"));
    // Type names show their declaration header, wherever they appear.
    let header = Some("record Invoice implements Eq");
    assert_eq!(h("Invoice implements", 0, 0).as_deref(), header);
    assert_eq!(h("-> Invoice:", 0, 3).as_deref(), header);
    assert_eq!(h("Invoice(id", 0, 0).as_deref(), header);
    assert_eq!(
        h("InvoiceId", 1, 0).as_deref(),
        Some("record InvoiceId(str)")
    );
    assert_eq!(h("Cents", 1, 0).as_deref(), Some("type Cents = int"));
    assert_eq!(h("id.value", 0, 3).as_deref(), None);
}

#[test]
fn definition_from_fields_and_type_names() {
    let decl = |needle: &str| {
        let at = RECORDS.find(needle).unwrap();
        let word: String = needle
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        Some((at, word))
    };
    // Field use, constructor keyword, `replace` keyword -> the field.
    let field = |needle: &str, n: usize, off: usize| {
        let a = analysis(RECORDS);
        let pos = RECORDS.match_indices(needle).nth(n).unwrap().0 + off;
        at(&a, FileId(0), pos)
            .and_then(|f| f.definition)
            .map(|d| (d.start, RECORDS[d.start..d.end].to_string()))
    };
    assert_eq!(field("inv.total", 0, 4), decl("total: Cents"));
    assert_eq!(field("total=3", 0, 0), decl("total: Cents"));
    assert_eq!(field("total=total", 0, 0), decl("total: Cents"));
    assert_eq!(field("self.total", 0, 5), decl("total: Cents"));
    assert_eq!(field("id=", 0, 0), decl("id: InvoiceId"));
    // Methods and properties -> their declaration.
    assert_eq!(field("inv.doubled", 0, 4), decl("doubled(self)"));
    assert_eq!(field("with_total(total=4", 0, 0), decl("with_total(self"));
    // Type names -> the record or alias.
    assert_eq!(field("Invoice(id", 0, 0), decl("Invoice implements"));
    assert_eq!(field("-> Invoice", 0, 3), decl("Invoice implements"));
    assert_eq!(field("InvoiceId", 1, 0), decl("InvoiceId(str)"));
    assert_eq!(field("InvoiceId(", 0, 0), decl("InvoiceId(str)"));
    assert_eq!(field("Cents", 1, 0), decl("Cents = int"));
}

const ENUMS: &str = "\
enum Shape:
    Circle(radius: int)
    Rect(width: int, height: int)
    Empty

record Point:
    x: int
    y: int

def identity[T](x: T) -> T:
    return x

def has[T: Eq](xs: list[T], x: T) -> bool:
    return False

def area(s: Shape) -> int:
    match s:
        case Circle(radius=r):
            return 3 * r * r
        case Rect(w, h) if w > h:
            return w * h
        case Empty:
            return 0
        case _:
            return 1

record ParseError:
    message: str

def parse(n: int) -> int raises ParseError:
    if n < 0:
        raise ParseError(message=\"negative\")
    return n

def use(p: Point) -> int:
    match p:
        case Point(x=0, y=y):
            return y
        case Point():
            return 0

def main() -> None:
    c = Shape.Circle(radius=2)
    e = Shape.Empty
    n = identity(5)
    b = has([1, 2], 3)
    v = parse(1) except err:
        return
    print(area(c), area(e), n, b, v)
";

#[test]
fn hover_on_enum_cases_patterns_and_generics() {
    let h = |needle, n, off| hover_at(ENUMS, needle, n, off);
    // The enum and its cases.
    assert_eq!(h("enum Shape", 0, 5).as_deref(), Some("enum Shape"));
    assert_eq!(
        h("Circle(radius: int)", 0, 0).as_deref(),
        Some("Shape.Circle(radius: int)")
    );
    assert_eq!(
        h("Shape.Circle(radius=2)", 0, 6).as_deref(),
        Some("Shape.Circle(radius: int)")
    );
    assert_eq!(h("Shape.Empty", 0, 6).as_deref(), Some("Shape.Empty"));
    // Cases and bindings in patterns.
    assert_eq!(
        h("case Circle(", 0, 5).as_deref(),
        Some("Shape.Circle(radius: int)")
    );
    assert_eq!(h("radius=r", 0, 0).as_deref(), Some("radius: int"));
    assert_eq!(h("radius=r", 0, 7).as_deref(), Some("r: int"));
    assert_eq!(h("case Rect(w, h)", 0, 10).as_deref(), Some("w: int"));
    assert_eq!(h("w > h", 0, 0).as_deref(), Some("w: int"));
    assert_eq!(h("case Empty", 0, 5).as_deref(), Some("Shape.Empty"));
    // Record patterns: the record and its fields.
    assert_eq!(h("Point(x=0", 0, 0).as_deref(), Some("record Point"));
    assert_eq!(h("x=0", 0, 0).as_deref(), Some("x: int"));
    assert_eq!(h("y=y", 0, 2).as_deref(), Some("y: int"));
    // Keyword arguments of a case constructor.
    assert_eq!(h("radius=2", 0, 0).as_deref(), Some("radius: int"));
    // Error types in `raises` and in `raise`; signatures show `raises`.
    assert_eq!(
        h("raises ParseError", 0, 8).as_deref(),
        Some("record ParseError")
    );
    assert_eq!(
        h("raise ParseError(", 0, 6).as_deref(),
        Some("record ParseError")
    );
    assert_eq!(
        h("parse(n: int)", 0, 0).as_deref(),
        Some("def parse(n: int) -> int raises ParseError")
    );
    // `except` bindings.
    assert_eq!(h("except err", 0, 7).as_deref(), Some("err: ParseError"));
    assert_eq!(h("v = parse", 0, 0).as_deref(), Some("v: int"));
    // Generic signatures: declared, and instantiated at each call.
    assert_eq!(
        h("identity[T]", 0, 0).as_deref(),
        Some("def identity[T](x: T) -> T")
    );
    assert_eq!(
        h("has[T: Eq]", 0, 0).as_deref(),
        Some("def has[T: Eq](xs: list[T], x: T) -> bool")
    );
    assert_eq!(
        h("identity(5)", 0, 0).as_deref(),
        Some("def identity(x: int) -> int")
    );
    assert_eq!(
        h("has([1, 2]", 0, 0).as_deref(),
        Some("def has(xs: list[int], x: int) -> bool")
    );
    assert_eq!(h("n = identity", 0, 0).as_deref(), Some("n: int"));
}

#[test]
fn definition_from_enum_cases_and_patterns() {
    let def = |needle: &str, n: usize, off: usize| {
        let a = analysis(ENUMS);
        let pos = ENUMS.match_indices(needle).nth(n).unwrap().0 + off;
        at(&a, FileId(0), pos)
            .and_then(|f| f.definition)
            .map(|d| (d.start, ENUMS[d.start..d.end].to_string()))
    };
    let decl = |needle: &str, n: usize| {
        let at = ENUMS.match_indices(needle).nth(n).unwrap().0;
        let word: String = needle
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        Some((at, word))
    };
    // A construction, a unit case and a pattern all go to the case.
    assert_eq!(def("Shape.Circle(", 0, 6), decl("Circle(radius: int)", 0));
    assert_eq!(def("Shape.Empty", 0, 6), decl("Empty\n\nrecord", 0));
    assert_eq!(def("case Circle(", 0, 5), decl("Circle(radius: int)", 0));
    assert_eq!(def("case Rect(w", 0, 5), decl("Rect(width", 0));
    assert_eq!(def("case Empty", 0, 5), decl("Empty\n\nrecord", 0));
    // A field name in a pattern or a construction goes to the field.
    assert_eq!(def("radius=r", 0, 0), decl("radius: int", 0));
    assert_eq!(def("radius=2", 0, 0), decl("radius: int", 0));
    // A binding goes to the pattern that binds it.
    assert_eq!(def("r * r", 0, 0), decl("r)", 0));
    assert_eq!(def("w * h", 0, 0), decl("w, h", 0));
    // A record pattern's name and fields.
    assert_eq!(def("Point(x=0", 0, 0), decl("Point:", 0));
    assert_eq!(def("x=0", 0, 0), decl("x: int", 0));
    // A generic function's name from its call.
    assert_eq!(def("identity(5)", 0, 0), decl("identity[T]", 0));
    // An error type in `raises` goes to its declaration.
    assert_eq!(def("raises ParseError", 0, 8), decl("ParseError:", 0));
}

const CONTRACT_SRC: &str = "\
contract Greeter[T]:
    id: str

    def name(subject: T) -> str


record Person:
    first: str


module Friendly implements Greeter[Person]:
    id = \"friendly\"

    def name(subject: Person) -> str:
        return subject.first


def main() -> None:
    print(Friendly.name(Person(first=\"Ada\")))
";

#[test]
fn hook_hover_and_definition_use_the_contract() {
    let hover = hover_at(CONTRACT_SRC, "name(subject: Person)", 0, 1).unwrap();
    assert_eq!(hover, "def name(subject: Person) -> str");
    let (_, text) = def_at(CONTRACT_SRC, "name(subject: Person)", 0).unwrap();
    assert_eq!(text, "name");
    let (start, _) = def_at(CONTRACT_SRC, "name(subject: Person)", 0).unwrap();
    assert_eq!(start, CONTRACT_SRC.find("name(subject: T)").unwrap());
}

const TRY_SRC: &str = "\
record Oops:
    message: str

enum Bad:
    NotFound(id: int)
    Gone

def boom(n: int) -> int raises Bad | Oops:
    if n > 0:
        raise Bad.NotFound(n)
    raise Oops(message=\"x\")

def run(n: int) -> str:
    try:
        return str(boom(n))
    except NotFound(id=found):
        return str(found)
    except Oops as problem:
        return problem.message
    except Gone:
        return \"gone\"
";

#[test]
fn hover_and_definition_in_try_except() {
    let h = |needle, n, off| hover_at(TRY_SRC, needle, n, off);
    // Bindings in `except` patterns have the error's types.
    assert_eq!(h("id=found", 0, 3).as_deref(), Some("found: int"));
    assert_eq!(h("as problem", 0, 3).as_deref(), Some("problem: Oops"));
    assert_eq!(h("problem.message", 0, 0).as_deref(), Some("problem: Oops"));
    // The case and the type are named in the pattern.
    assert_eq!(
        h("except NotFound", 0, 7).as_deref(),
        Some("Bad.NotFound(id: int)")
    );
    assert_eq!(h("except Oops", 0, 7).as_deref(), Some("record Oops"));
    // The signature of a function that raises.
    assert_eq!(
        h("boom(n: int)", 0, 0).as_deref(),
        Some("def boom(n: int) -> int raises Bad | Oops")
    );
    // A use of a binding goes to the pattern that binds it.
    let (at_def, text) = def_at(TRY_SRC, "found)", 0).unwrap();
    assert_eq!(text, "found");
    assert_eq!(at_def, TRY_SRC.find("found").unwrap());
    let (_, text) = def_at(TRY_SRC, "problem.message", 0).unwrap();
    assert_eq!(text, "problem");
    // The error type in `raises` goes to its declaration.
    let (at_def, text) = def_at(TRY_SRC, "Bad | Oops", 0).unwrap();
    assert_eq!(text, "Bad");
    assert_eq!(at_def, TRY_SRC.find("Bad:").unwrap());
}

const DOCS: &str = "\
record Signup:
    \"\"\"Sign-up form.

        Spans lines.
        \"\"\"
    handle: str
        \"\"\"Shown as @handle.\"\"\"
    age: int = 18

def main() -> None:
    s = Signup(handle=\"a\")
    print(s.handle, s.age)
";

#[test]
fn hover_shows_docstrings_on_records_and_fields() {
    let h = |needle, n, off| hover_at(DOCS, needle, n, off);
    let record = Some("record Signup\n\nSign-up form.\n\nSpans lines.");
    // The record name, at its declaration and at a use, with the doc
    // trimmed of blank lines and shared indentation.
    assert_eq!(h("Signup", 0, 0).as_deref(), record);
    assert_eq!(h("Signup(", 0, 0).as_deref(), record);
    let handle = Some("handle: str\n\nShown as @handle.");
    // A field at its declaration, an access and a constructor keyword.
    assert_eq!(h("handle: str", 0, 0).as_deref(), handle);
    assert_eq!(h("s.handle", 0, 2).as_deref(), handle);
    assert_eq!(h("handle=", 0, 0).as_deref(), handle);
    // Without a doc, nothing is added.
    assert_eq!(h("s.age", 0, 2).as_deref(), Some("age: int"));
    assert_eq!(
        hover_at(RECORDS, "Invoice implements", 0, 0).as_deref(),
        Some("record Invoice implements Eq")
    );
}

#[test]
fn hover_on_a_narrowed_attribute_shows_the_narrowed_type() {
    let src = "\
record Doc:
    title: str | None

def f(d: Doc) -> str:
    if d.title is None:
        return \"\"
    return d.title
";
    assert_eq!(
        hover_at(src, "title is", 0, 0).as_deref(),
        Some("title: str | None")
    );
    assert_eq!(
        hover_at(src, "title\n", 0, 0).as_deref(),
        Some("title: str")
    );
}

#[test]
fn hover_marks_a_parameter_with_a_default() {
    let src = "def pad(s: str, fill: str = \"-\") -> str:\n    return s + fill\n\ndef main() -> None:\n    print(pad(\"x\"))\n";
    assert_eq!(
        hover_at(src, "pad", 1, 0).as_deref(),
        Some("def pad(s: str, fill: str = ...) -> str")
    );
}

#[test]
fn hover_marks_a_function_the_runtime_provides() {
    let src = "def main() -> None:\n    pairs = enumerate([1])\n";
    assert_eq!(
        hover_at(src, "enumerate", 0, 0).as_deref(),
        Some("extern def enumerate(xs: list[int]) -> list[tuple[int, int]]")
    );
}

#[test]
fn hover_on_a_field_reference_shows_the_field_type() {
    use std::path::{Path, PathBuf};
    let src = "record Post:\n    text: str\n\n\ndef main() -> None:\n    f = Post.text\n";
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| {
        (p == Path::new("/proj/main.ouro"))
            .then(|| src.to_string())
            .ok_or_else(|| "missing".to_string())
    };
    let mut map = SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read).into_analysis();
    let file = (0..map.len())
        .map(|i| FileId(i as u32))
        .find(|f| map.file(*f).path.ends_with("main.ouro"))
        .unwrap();
    assert!(
        a.diagnostics.iter().all(|d| !d.is_error()),
        "{:?}",
        a.diagnostics
    );
    let pos = src.match_indices("text").nth(1).unwrap().0;
    let hover = at(&a, file, pos).and_then(|f| f.hover);
    assert_eq!(hover.as_deref(), Some("text: Field[Post, str]"));
}

const EXT_SRC: &str = "\
contract Describe:
    def describe(self) -> str

record Box[T]:
    item: T

[T: Describe] Box[T] implements Describe:
    def describe(self) -> str:
        return self.item.describe()
";

#[test]
fn an_implementation_outside_the_declaration_has_hover_and_definitions() {
    assert_eq!(hover_at(EXT_SRC, "self.item", 0, 5).unwrap(), "item: T");
    let (_, text) = def_at(EXT_SRC, "item.describe", 0).unwrap();
    assert_eq!(text, "item");
}

#[test]
fn hover_on_a_stub_shows_its_dots() {
    assert_eq!(
        hover_at("def later(x: int) -> int: ...\n", "later", 0, 0).as_deref(),
        Some("def later(x: int) -> int: ...")
    );
}

#[test]
fn hover_on_a_value_type_reads_core_without_its_rust_value() {
    let src = "def f(x: float) -> int:\n    return int(x)\n";
    assert_eq!(
        hover_at(src, "float", 0, 0).as_deref(),
        Some("record float implements Add[float, float], Sub[float, float], Mul[float, float], Div[float, float], Pow[float, float], Neg[float], ToInt, Sum, Display\n\nA 64-bit floating-point number. Not `Eq`: compare with a tolerance.")
    );
}

#[test]
fn hover_on_a_method_shows_the_receivers_type_arguments() {
    let src = "record Box[T]:\n    item: T\n\n    def or_else(self, other: T) -> T:\n        return self.item\n\ndef f(b: Box[int], xs: list[int], d: dict[str, int]) -> None:\n    _ = b.or_else(1)\n    _ = xs.map(fn(x) => x + 1)\n    _ = d.set(\"a\", 1)\n";
    assert_eq!(
        hover_at(src, "or_else(1)", 0, 0).as_deref(),
        Some("def or_else(self, other: int) -> int")
    );
    assert_eq!(
        hover_at(src, "map", 0, 0).as_deref(),
        Some("def map(self, f: fn(int) -> int) -> list[int]")
    );
    assert_eq!(
        hover_at(src, "set(", 0, 0).as_deref(),
        Some("def set(self, k: str, v: int) -> dict[str, int]")
    );
}

#[test]
fn hover_on_date_reads_the_dates_module() {
    let h = hover_at("def f(d: Date) -> int:\n    return d.year\n", "Date", 0, 0).unwrap();
    assert!(
        h.starts_with("record Date implements Eq, Display\n\nA calendar day, years 1 to 9999."),
        "{h}"
    );
}

#[test]
fn a_quote_statement_name_is_a_local_binding() {
    let src = "\
from macros import Syntax, Use
macro m(use: Use) -> Syntax:
    quote body:
        x = 1
        return x
    return body
";
    let name = src.find("body").unwrap();
    assert_eq!(def_at(src, "body", 1), Some((name, "body".into())));
}
