use super::*;
use crate::driver::span::FileId;
use crate::pipeline::parser::parse;

/// All errors (syntax and semantic), as messages in source order.
/// Warnings (unused names) are tested in [`crate::pipeline::sema::unused`].
pub(crate) fn diags(src: &str) -> Vec<String> {
    let out = parse(FileId(0), src);
    let syntax: Vec<Span> = out.diagnostics.iter().map(|d| d.span).collect();
    let (_, sema) = crate::pipeline::sema::analyze(&out.tree, src, &syntax);
    let mut all = out.diagnostics;
    all.extend(sema.into_iter().filter(Diagnostic::is_error));
    all.sort_by_key(|d| d.span.start);
    all.into_iter().map(|d| d.message).collect()
}

pub(crate) fn ok(src: &str) {
    let d = diags(src);
    assert!(d.is_empty(), "{d:?}\n{src}");
}

pub(crate) fn notes(src: &str) -> Vec<String> {
    let out = parse(FileId(0), src);
    let (_, sema) = crate::pipeline::sema::analyze(&out.tree, src, &[]);
    sema.into_iter().flat_map(|d| d.notes).collect()
}

pub(crate) fn typed(src: &str) -> Typed {
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty());
    let (typed, mut d) = crate::pipeline::sema::analyze(&out.tree, src, &[]);
    d.retain(Diagnostic::is_error);
    assert!(
        d.is_empty(),
        "{:?}",
        d.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
    typed
}

/// The span of the last `needle` inside the first occurrence of `context`.
pub(crate) fn span_in(src: &str, context: &str, needle: &str) -> Span {
    let start = src.find(context).expect("context") + context.rfind(needle).expect("needle");
    Span::new(FileId(0), start, start + needle.len())
}

#[test]
fn coercions_are_recorded() {
    let src = "def f(n: int) -> int | None:\n    if n > 0:\n        return n\n    return None\n";
    let t = typed(src);
    let opt = optional(t.int());
    assert_eq!(t.coercions.get(&span_in(src, "return n", "n")), Some(&opt));
    assert_eq!(
        t.coercions.get(&span_in(src, "return None", "None")),
        Some(&opt)
    );
    let src = "def g(x: int | None) -> None:\n    pass\n\ndef main() -> None:\n    g(5)\n    y = 1 if True else None\n";
    let t = typed(src);
    assert_eq!(t.coercions.get(&span_in(src, "g(5)", "5")), Some(&opt));
    assert_eq!(t.coercions.get(&span_in(src, "= 1 if", "1")), Some(&opt));
    assert_eq!(
        t.expr_types[&span_in(src, "1 if True else None", "1 if True else None")],
        opt
    );
}

#[test]
fn optional_annotations_flatten() {
    let src = "def main() -> None:\n    x: int | None | None = 1\n    y: None | str = None\n";
    let t = typed(src);
    assert_eq!(t.local_types[0], optional(t.int()));
    assert_eq!(t.local_types[1], optional(t.str()));
}

#[test]
fn optional_widening_in_args_and_returns() {
    ok("def g(x: int | None) -> int | None:\n    return x\n\ndef f() -> int | None:\n    return g(1)\n");
    let d = diags(
        "def g(x: int) -> int:\n    return x\n\ndef f(y: int | None) -> int:\n    return g(y)\n",
    );
    assert_eq!(d, ["expected `int`, found `int | None`"]);
}

#[test]
fn discards() {
    assert_eq!(
        diags("def g() -> int:\n    return 1\n\ndef f() -> None:\n    g()\n"),
        ["the result of this call is not used"]
    );
    ok("def g() -> int:\n    return 1\n\ndef f() -> None:\n    _ = g()\n    print(1)\n");
    assert_eq!(
        diags("def f(x: int) -> None:\n    x\n"),
        ["only a call can be used as a statement"]
    );
    assert_eq!(
        diags("def f() -> None:\n    \"doc\"\n"),
        ["only a call can be used as a statement"]
    );
}

#[test]
fn no_cascades() {
    // An unknown name: nothing downstream.
    assert_eq!(
        diags("def f() -> int:\n    x = foo + 1\n    return x * 2.0\n"),
        ["unknown name `foo`"]
    );
    // An unknown type in a signature: nothing downstream.
    assert_eq!(
        diags("def f(x: Foo) -> int:\n    return x + 1\n"),
        ["unknown type `Foo`"]
    );
    // A syntax error node: nothing downstream.
    assert_eq!(
        diags("def f() -> int:\n    x = 1 +\n    return x\n"),
        ["expected an expression, found the end of the line"]
    );
    // A broken statement may or may not return.
    assert_eq!(
        diags("def f() -> int:\n    retrun 1\n"),
        ["expected the end of the line, found `1`"]
    );
    assert_eq!(
        diags("def f(x: int) -> int:\n    returnx\n"),
        ["unknown name `returnx`"]
    );
    // A header error: calls aren't checked against a guessed signature.
    assert_eq!(
        diags("def g(a) -> int:\n    return 1\n\ndef f() -> int:\n    return g(1, 2)\n"),
        ["parameter `a` needs a type annotation, as in `a: int`"]
    );
    // `if x = 3` is reported once.
    assert_eq!(
        diags("def f(x: int) -> None:\n    if x = 3:\n        pass\n"),
        ["use `==` to compare values; `=` binds a name"]
    );
    // Shadowing reports the binding; later uses see the new binding.
    assert_eq!(
        diags("def f(x: int) -> str:\n    x = \"a\"\n    return x\n"),
        ["`x` is already bound"]
    );
}

#[test]
fn independent_errors_are_all_reported() {
    let src = "def f() -> int:\n    return \"a\"\n\ndef g() -> str:\n    return 1\n\ndef h() -> None:\n    x = 1 +\n\ndef k() -> bool:\n    return 1.0 == 2.0\n";
    assert_eq!(
        diags(src),
        [
            "expected `int`, found `str`",
            "expected `str`, found `int`",
            "expected an expression, found the end of the line",
            "`==` doesn't work on `float`",
        ]
    );
}

#[test]
fn smallest_int() {
    let src = "def main() -> None:\n    x = -9223372036854775808\n    print(x)\n";
    let t = typed(src);
    assert_eq!(t.local_types[0], t.int());
}

pub(crate) const REC: &str = "\
record Line implements Eq:
    name: str
    cents: int
    qty: int = 1
    note: str | None = None

    property total(self) -> int:
        return self.cents * self.qty

    def scaled(self, by: int) -> Line:
        return replace(self, qty=self.qty * by)

record Id(str)
record Count(int)
type Cents = int

";

pub(crate) fn rec(body: &str) -> Vec<String> {
    diags(&format!(
        "{REC}def f(l: Line, i: Id, c: Count) -> None:\n{body}"
    ))
}

#[test]
fn field_paths_narrow_and_properties_do_not() {
    let src = "\
record In:
    v: int | None

record R:
    a: int | None
    inner: In | None

    property p(self) -> int | None:
        return self.a

def f(r: R) -> int:
    if r.a is None:
        return 0
    if r.inner is not None and r.inner.v is not None:
        return r.a + r.inner.v
    return r.a
";
    ok(src);
    let t = typed(src);
    assert!(t.unwraps.contains(&span_in(src, "return r.a\n", "r.a")));
    let src = "\
record R:
    a: int | None

    property p(self) -> int | None:
        return self.a

def f(r: R) -> int:
    if r.p is not None:
        return r.p
    return 0
";
    assert_eq!(diags(src), ["expected `int`, found `int | None`"]);
}

#[test]
fn names_and_types_share_a_namespace() {
    assert_eq!(
        diags("record R:\n    a: int\n\ndef R() -> None:\n    pass\n"),
        ["`R` is already defined"]
    );
    assert_eq!(
        diags("record R:\n    a: int\n\ndef f() -> None:\n    R = 1\n"),
        ["`R` is already defined as a record"]
    );
}

pub(crate) const SHAPES: &str = "\
enum Shape:
    Circle(radius: int)
    Rect(width: int, height: int)
    Empty

";

pub(crate) fn shapes(body: &str) -> Vec<String> {
    diags(&format!("{SHAPES}{body}"))
}

#[test]
fn generic_types() {
    let page = "record Page[T] implements Eq:\n    items: list[T]\n    n: int\n\n";
    ok(&format!(
        "{page}def f() -> int | None:\n    p = Page(items=[1, 2], n=1)\n    return p.items[0]\n"
    ));
    // Field types are instantiated.
    assert_eq!(
        diags(&format!(
            "{page}def f() -> str:\n    p = Page(items=[1, 2], n=1)\n    return p.items\n"
        )),
        ["expected `str`, found `list[int]`"]
    );
    // Conditional `Eq`.
    ok(&format!(
        "{page}def f() -> bool:\n    return Page(items=[1], n=1) == Page(items=[1], n=2)\n"
    ));
    assert_eq!(
        diags(&format!(
            "{page}def f() -> bool:\n    return Page(items=[1.5], n=1) == Page(items=[1.5], n=2)\n"
        )),
        ["`==` doesn't work on `Page[float]`"]
    );
    // Type arguments are checked.
    assert_eq!(
        diags(&format!("{page}def f(p: Page) -> int:\n    return 1\n")),
        ["`Page` takes 1 type argument, as in `Page[T]`"]
    );
    assert_eq!(
        diags(&format!(
            "{page}def f(p: Page[int, int]) -> int:\n    return 1\n"
        )),
        ["`Page` takes 1 type argument, as in `Page[T]`"]
    );
    assert_eq!(
        diags("def f(p: int[str]) -> int:\n    return 1\n"),
        ["`int` doesn't take type arguments"]
    );
    // Every enum parameter must be used.
    assert_eq!(
        diags("enum E[T, U]:\n    A(x: T)\n"),
        ["the type parameter `U` is never used"]
    );
}

#[test]
fn result_ok_and_err_are_removed() {
    assert_eq!(
        diags("def f() -> Result[int, str]:\n    return 1\n"),
        ["`Result` doesn't exist in Ouro"]
    );
    assert_eq!(
        diags("def f() -> int:\n    return Ok(1)\n"),
        ["`Ok` doesn't exist in Ouro"]
    );
    assert_eq!(
        diags("def f() -> int:\n    return Err(\"x\")\n"),
        ["`Err` doesn't exist in Ouro"]
    );
    // A user's own `Ok` case still works.
    ok("enum Status:\n    Ok\n    Bad\n\ndef f() -> Status:\n    return Status.Ok\n");
    assert_eq!(
            diags("enum Status:\n    Bad\n\ndef f(s: Status) -> int:\n    match s:\n        case Ok:\n            return 1\n        case Bad:\n            return 2\n"),
            ["`Status` has no case `Ok`"]
        );
}

const ERRS: &str = "\
record Oops:
    message: str

enum Bad:
    NotFound(id: int)
    Locked
    Gone

enum Other:
    Locked
    Weird

def boom(n: int) -> int raises Oops:
    raise Oops(message=\"x\")

def multi(n: int) -> int raises Bad | Oops:
    if n > 0:
        raise Bad.Gone
    raise Oops(message=\"y\")

";

pub(crate) fn errs(body: &str) -> Vec<String> {
    diags(&format!("{ERRS}{body}"))
}

pub(crate) fn errs_ok(body: &str) {
    let d = errs(body);
    assert!(d.is_empty(), "{d:?}\n{body}");
}

// ----- functions as values --------------------------------------------

pub(crate) const FNS: &str = "record Student:\n    name: str\n    total: float\n\n    def average(self) -> float:\n        return self.total / 2.0\n\nrecord Oops:\n    message: str\n\ndef inc(x: int) -> int:\n    return x + 1\n\ndef boom(x: int) -> int raises Oops:\n    raise Oops(message=\"x\")\n\ndef first[T](xs: list[T]) -> T | None:\n    return xs.find(fn(x) => True)\n\n";

pub(crate) fn fns(body: &str) -> Vec<String> {
    diags(&format!("{FNS}{body}"))
}

pub(crate) fn fns_ok(body: &str) {
    let d = fns(body);
    assert!(d.is_empty(), "{d:?}\n{body}");
}

#[test]
fn fold_takes_its_accumulator_from_the_expected_type() {
    fns_ok("def f(xs: list[int]) -> int | None:\n    best: int | None = xs.fold(None, fn(acc, x) => x)\n    return best\n");
    // Without one it is the starting value's type.
    assert_eq!(
            fns("def f(xs: list[int]) -> None:\n    best = xs.fold(None, fn(acc, x) => x)\n    print(len(xs))\n"),
            ["expected `None`, found `int`"]
        );
    fns_ok("def f(xs: list[float]) -> float:\n    return xs.fold(0.0, fn(acc, x) => acc + x)\n");
}

#[test]
fn a_raise_parameter_binds_everything_a_lambda_raises() {
    let defs = "record A:\n    n: int\n\nrecord B:\n    n: int\n\ndef apply[T, E](x: T, g: fn(T) -> int raises E) -> int raises E:\n    return g(x)\n\ndef go(n: int) -> int raises A | B:\n    if n > 0:\n        raise A(n=n)\n    raise B(n=n)\n\n";
    ok(&format!(
        "{defs}def h() -> int raises A | B:\n    return apply(1, fn(x) => go(x))\n"
    ));
    assert_eq!(
        diags(&format!(
            "{defs}def h() -> int raises A:\n    return apply(1, fn(x) => go(x))\n"
        )),
        ["`apply` can raise `B`, which `h` doesn't declare"]
    );
}

#[test]
fn a_value_type_hides_its_rust_value() {
    assert_eq!(
        diags("def f(n: int) -> None:\n    _ = n.value\n"),
        ["an `int` has no field `value`"]
    );
    assert_eq!(
        diags("def f() -> None:\n    _ = bool\n"),
        ["`bool` is a type, not a value"]
    );
}

#[test]
fn dates_are_in_scope_without_an_import() {
    assert_eq!(
        diags("def f() -> int:\n    return Date.of(2026, 2, 14)\n"),
        ["expected `int`, found `Date | None`"]
    );
}

#[test]
fn the_helpers_of_dates_are_private() {
    assert_eq!(
        diags("def f() -> None:\n    _ = date_year\n"),
        ["unknown name `date_year`"]
    );
}

#[test]
fn a_datetime_reads_its_date() {
    assert_eq!(
        diags("def f(t: DateTime) -> str:\n    return t.date\n"),
        ["expected `str`, found `Date`"]
    );
}

#[test]
fn lists_dicts_and_optionals_are_printable() {
    fns_ok("def f(xs: list[list[str]], d: dict[str, int | None]) -> None:\n    print(xs)\n    print(d)\n    print(f\"{xs} {str(d)}\")\n");
}
