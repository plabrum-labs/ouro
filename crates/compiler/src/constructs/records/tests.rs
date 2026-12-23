use crate::driver::span::FileId;
use crate::pipeline::parser::parse;
use crate::pipeline::parser::tests::parse_ok;
use crate::pipeline::sema::checker::tests::{diags, ok};
use crate::pipeline::sema::checker::tests::{rec, REC};
use crate::pipeline::sema::typed::ConstCheck;
use crate::pipeline::tree::{member_name, params, relation, v, Kind};

#[test]
fn records() {
    let src = "\
record Invoice implements Eq:
    id: str
    note: str | None = None

    property total(self) -> int:
        return 0

    def with_note(self, note: str) -> Invoice:
        return replace(self, note=note)
";
    let m = parse_ok(src);
    let d = v::DeclParts(&m[0]);
    assert_eq!((d.kind(), d.name().text()), (Kind::Record, "Invoice"));
    assert!(d.body().is_none() && d.params().is_none());
    let rel = relation(d).unwrap().targets().next().unwrap();
    assert!(matches!(rel, v::TypeExpr::TName(n) if n.name().text() == "Eq"));
    let members: Vec<v::Member> = d.members().items().collect();
    assert_eq!(members.len(), 4);
    let v::Member::Field(note) = members[1] else {
        panic!("a field")
    };
    assert_eq!(note.name().text(), "note");
    assert!(matches!(note.ty(), v::TypeExpr::TUnion(_)));
    assert!(matches!(note.default().unwrap(), v::Expr::NoneLit(_)));
    let v::Member::Decl(total) = members[2] else {
        panic!("a property")
    };
    assert_eq!(total.parts().kind(), Kind::Property);
    let ps = params(total.parts()).unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(
        (ps[0].name().as_str(), ps[0].ty().is_none()),
        ("self", true)
    );
    let v::Member::Decl(method) = members[3] else {
        panic!("a method")
    };
    assert_eq!(method.parts().kind(), Kind::Def);
    let ps = params(method.parts()).unwrap();
    assert!(ps[0].ty().is_none() && ps[1].ty().is_some());
}

#[test]
fn record_errors_recover_per_member() {
    let src = "\
record Empty:

record Good:
    a = 1
    b: int
    pass
    def broken(self) int:
        return 1
    c: str

property p(self) -> int:
    return 1

type Bad str
";
    let out = parse(FileId(0), src);
    let msgs: Vec<_> = out.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(
        msgs,
        [
            "expected an indented record body with at least one field",
            "a field needs a type, as in `a: int = ...`",
            "expected a field (`name: type`), a method (`def`) or a `property` in the record body",
            "this method needs a return type after its parameters, as in `-> None`",
            "a `property` belongs inside a `record`",
            "expected `=` after the type name, as in `type Name = str`, found `str`",
        ]
    );
    let good = v::DeclParts(&out.tree[1]);
    let names: Vec<_> = good
        .members()
        .items()
        .map(|m| member_name(m).unwrap().text())
        .collect();
    assert_eq!(names, ["b", "broken", "c"]);
}

#[test]
fn assigning_a_field_suggests_replace() {
    let out = parse(FileId(0), "def f(inv: R) -> None:\n    inv.total = 120\n");
    assert_eq!(
        out.diagnostics[0].message,
        "records are immutable, so a field can't be reassigned"
    );
    assert_eq!(
        out.diagnostics[0].notes,
        ["make an updated copy with `replace(inv, total=120)`"]
    );
}

#[test]
fn records_check() {
    ok(&format!("{REC}def f(l: Line) -> int:\n    m = Line(name=\"a\", cents=1)\n    n = replace(m, qty=2, note=None)\n    _ = Line.scaled(n, by=2) == l.scaled(2)\n    return l.total + l.cents + n.qty\n"));
    assert_eq!(
        rec("    _ = Line(name=\"a\")\n"),
        ["missing field `cents` in `Line(...)`"]
    );
    assert_eq!(
        rec("    _ = Line(\"a\", 1)\n"),
        ["`Line` must be constructed with named fields"]
    );
    assert_eq!(
        rec("    _ = Line(name=\"a\", cents=\"1\")\n"),
        ["expected `int`, found `str`"]
    );
    assert_eq!(
        rec("    _ = Line(name=\"a\", cents=1, cent=2)\n"),
        ["`Line` has no field named `cent`"]
    );
    assert_eq!(
        rec("    _ = Line(name=\"a\", cents=1, cents=2)\n"),
        ["field `cents` is given twice"]
    );
    assert_eq!(
        rec("    _ = Line(name=\"a\", cents=1, total=2)\n"),
        ["`Line` has no field named `total`"]
    );
    assert_eq!(
        rec("    _ = replace(l, nme=\"b\")\n"),
        ["`Line` has no field named `nme`"]
    );
    assert_eq!(
        rec("    _ = replace(l, qty=\"b\")\n"),
        ["expected `int`, found `str`"]
    );
    assert_eq!(
        rec("    _ = replace(1, qty=1)\n"),
        ["`replace` works only on records, not on an `int`"]
    );
    assert_eq!(rec("    _ = l.nme\n"), ["`Line` has no field `nme`"]);
    assert_eq!(
        rec("    _ = l.scaled\n"),
        ["`scaled` is a method; call it with `l.scaled(...)`"]
    );
    assert_eq!(
        rec("    _ = l.total()\n"),
        ["`total` is a property; read it without parentheses, as in `l.total`"]
    );
    assert_eq!(
        rec("    _ = l.cents()\n"),
        ["`cents` is a field of `Line`, not a method; read it without parentheses: `l.cents`"]
    );
    assert_eq!(
        rec("    _ = l.scaled(\"2\")\n"),
        ["expected `int`, found `str`"]
    );
    assert_eq!(
        rec("    _ = Line.scaled(l)\n"),
        ["missing argument `by` in call to `Line.scaled`"]
    );
    assert_eq!(
        rec("    _ = Line\n"),
        ["`Line` is a record type, not a value"]
    );
    assert_eq!(rec("    print(l)\n"), ["a `Line` value can't be printed"]);
    // A `T | None` field needs a value unless it has a default.
    assert_eq!(
        diags("record R:\n    a: int | None\n\ndef f() -> R:\n    return R()\n"),
        ["missing field `a` in `R(...)`"]
    );
    ok("record R:\n    a: int | None\n\ndef f() -> R:\n    return R(a=None)\n");
}

#[test]
fn records_are_nominal() {
    let src = "record A:\n    x: int\n\nrecord B:\n    x: int\n\ndef f(a: A) -> B:\n    return a\n";
    assert_eq!(diags(src), ["expected `B`, found `A`"]);
}

#[test]
fn ord_needs_display() {
    assert_eq!(
        diags("record Q implements Ord:\n    n: int\n\n    def compare(self, other: Q) -> int:\n        return self.n - other.n\n"),
        ["`Q` implements `Ord`, so it needs `Display` too: add `Display` to its `implements` and a `def display(self) -> str`"]
    );
}

#[test]
fn record_declarations() {
    assert_eq!(
        diags("record R implements Eq:\n    a: float\n    b: int\n"),
        ["`==` doesn't work on `float`"]
    );
    assert_eq!(
        diags("record S:\n    a: int\n\nrecord R implements Eq:\n    s: S | None\n"),
        ["`==` doesn't work on `S | None`"]
    );
    ok("record S implements Eq:\n    a: int\n\nrecord R implements Eq:\n    s: S | None\n    i: Id\n\nrecord Id(str)\n");
    assert_eq!(
        diags("record R implements Ord, Display:\n    a: int\n"),
        [
            "`R` implements `Ord`, so it needs a method `compare`",
            "`R` implements `Display`, so it needs a method `display`"
        ]
    );
    assert_eq!(
            diags("record R:\n    a: int = 1 + 2\n    b: str = f\"x\"\n    c: int = -1\n    d: int = \"x\"\n"),
            ["expected `int`, found `str`"]
        );
    assert_eq!(
        diags("record R:\n    a: int\n    a: str\n"),
        ["`a` is already declared in `R`"]
    );
    assert_eq!(
            diags("record R:\n    a: int\n\n    def n(self: R) -> int:\n        return 1\n\n    property p(self, x: int) -> int:\n        return x\n"),
            [
                "`self` is written without a type",
                "a property takes only `self`",
            ]
        );
}

#[test]
fn self_containing_records() {
    assert_eq!(
        diags("record N:\n    next: N\n"),
        ["the record `N` would be infinitely large"]
    );
    // Reported once per cycle.
    assert_eq!(
        diags("record A:\n    b: B\n\nrecord B:\n    a: A\n\nrecord C:\n    a: A\n"),
        ["the record `A` would be infinitely large"]
    );
    // Through a record that wraps a value, too; through an optional
    // it's fine.
    assert_eq!(
        diags("record W(N)\n\nrecord N:\n    w: W\n"),
        ["the record `N` would be infinitely large"]
    );
    ok("record N:\n    next: N | None\n");
}

#[test]
fn wrapping_records_check() {
    ok(&format!("{REC}def f(i: Id, c: Count) -> bool:\n    j = Id(\"x\")\n    return i == j and c < Count(3) and i.value == \"x\" and Id(value=\"y\") != i\n"));
    assert_eq!(
        rec("    _ = Count(1) + c\n"),
        ["`+` doesn't work on `Count`"]
    );
    assert_eq!(rec("    s: str = i\n"), ["expected `str`, found `Id`"]);
    assert_eq!(rec("    j: Id = \"x\"\n"), ["expected `Id`, found `str`"]);
    assert_eq!(rec("    _ = Id(1)\n"), ["expected `str`, found `int`"]);
    assert_eq!(rec("    _ = i.raw\n"), ["`Id` has no field `raw`"]);
    assert_eq!(rec("    print(i)\n"), ["an `Id` value can't be printed"]);
    assert_eq!(
        rec("    _ = i == c\n"),
        ["can't compare `Id` with `Count` using `==`"]
    );
    assert_eq!(
        diags("record A(B)\nrecord B(A | None)\n"),
        ["the record `A` is defined in terms of itself"]
    );
    // Methods, properties and `implements Eq`, like any record.
    ok("\
record Cents(int) implements Eq:
    def dollars(self) -> int:
        return self.value // 100

    property even(self) -> bool:
        return self.value % 2 == 0

def f(c: Cents) -> int:
    g = Cents.dollars
    return c.dollars() + g(c) if c.even and c == Cents(2) else 0
");
    assert_eq!(
        diags("record F(float) implements Eq\n"),
        ["`==` doesn't work on `float`"]
    );
    assert_eq!(
        diags("record V(int):\n    def value(self) -> int:\n        return 1\n"),
        ["`value` is the value `V` wraps, so it can't be declared again"]
    );
    assert_eq!(
        rec("    _ = i.value()\n"),
        ["`value` is the value `Id` wraps; read it without parentheses, as in `i.value`"]
    );
    assert_eq!(rec("    _ = i.size()\n"), ["`Id` has no method `size`"]);
    assert_eq!(
        rec("    match i:\n        case Id(v):\n            pass\n"),
        ["`Id` wraps one value, so it has no pattern"]
    );
    assert_eq!(
        diags("record Id(str)\n\ndef g() -> None raises Id:\n    return None\n"),
        ["`Id` can't be raised"]
    );
}

fn doc_text<'a>(d: Option<v::Doc<'a>>) -> Option<&'a str> {
    d.map(|d| d.text())
}

#[test]
fn record_and_field_docstrings() {
    let src = "\
record Signup:
    \"\"\"Sign-up form.\"\"\"
    handle: str
        \"\"\"Shown as @handle.\"\"\"
    age: int
";
    let m = parse_ok(src);
    let d = v::DeclParts(&m[0]);
    assert_eq!(doc_text(d.doc()), Some("Sign-up form."));
    let docs: Vec<_> = d
        .members()
        .items()
        .map(|m| match m {
            v::Member::Field(f) => doc_text(f.doc()),
            _ => panic!("a field"),
        })
        .collect();
    assert_eq!(docs, [Some("Shown as @handle."), None]);
}

#[test]
fn wrapped_record_with_only_a_docstring() {
    let m = parse_ok("record Handle(str):\n    \"\"\"A handle.\"\"\"\n");
    let d = v::DeclParts(&m[0]);
    assert_eq!(doc_text(d.doc()), Some("A handle."));
    assert_eq!(d.members().items().len(), 0);
}

fn parse_errors(src: &str) -> Vec<String> {
    let out = parse(FileId(0), src);
    out.diagnostics.iter().map(|d| d.message.clone()).collect()
}

#[test]
fn plain_record_with_only_a_docstring_is_an_error() {
    assert_eq!(
        parse_errors("record R:\n    \"\"\"Nothing else.\"\"\"\n"),
        ["expected an indented record body with at least one field"]
    );
}

#[test]
fn misplaced_docstring_is_an_error() {
    let msg = "a docstring goes on the first line of a record body or indented under a field";
    assert_eq!(
        parse_errors("record R:\n    a: int\n    \"\"\"Late.\"\"\"\n    b: int\n"),
        [msg]
    );
    let out = parse(
        FileId(0),
        "record R:\n    a: int\n    \"\"\"Late.\"\"\"\n    b: int\n",
    );
    let Some(v::Member::Field(b)) = v::DeclParts(&out.tree[0]).members().items().nth(1) else {
        panic!("a field")
    };
    assert_eq!(b.name().text(), "b");
}

#[test]
fn docstring_in_an_expression_is_an_error() {
    let msg =
        "triple-quoted strings are only docstrings; use `join([...], \"\\n\")` for multi-line text";
    assert_eq!(parse_errors("x = \"\"\"hi\"\"\"\n"), [msg]);
    assert_eq!(
        parse_errors("def f() -> None:\n    \"\"\"hi\"\"\"\n"),
        [msg]
    );
}

#[test]
fn checked_needs_the_import() {
    assert_eq!(
        diags("record R implements Checked:\n    a: int\n"),
        ["`Checked` isn't available in this file"]
    );
}

/// The errors of one project file `main.ouro`.
fn project_errors(src: &str) -> Vec<String> {
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| -> Result<String, String> {
        if p == Path::new("/proj/main.ouro") {
            Ok(src.to_string())
        } else {
            Err("missing".to_string())
        }
    };
    let mut map = crate::SourceMap::new();
    crate::check_project(&mut map, &spec, &read)
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.clone())
        .collect()
}

/// A checked record `R` with the given `check` member, in a project.
fn checked_errors(check: &str) -> Vec<String> {
    project_errors(&format!(
        "from checks import Checked, Invalid\n\nrecord Other:\n    m: str\n\nrecord R implements Checked:\n    a: int\n{check}\n\ndef main() -> None:\n    pass\n"
    ))
}

const WRONG: &str = "`check` must be `def check(self) -> None raises Invalid`";

#[test]
fn checked_with_the_import_has_no_relation_error() {
    let errors = checked_errors(
        "\n    def check(self) -> None raises Invalid:\n        if self.a < 0:\n            raise Invalid(message=\"negative\")\n",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn checked_needs_a_check_method() {
    assert_eq!(
        checked_errors(""),
        ["a record that implements `Checked` needs `def check(self) -> None raises Invalid`"]
    );
}

#[test]
fn checked_signature_is_validated() {
    for check in [
        "\n    def check(self, n: int) -> None raises Invalid:\n        pass\n",
        "\n    def check(self) -> int raises Invalid:\n        return 1\n",
        "\n    def check(self) -> None:\n        pass\n",
        "\n    def check(self) -> None raises Invalid | Other:\n        pass\n",
        "\n    property check(self) -> None:\n        pass\n",
    ] {
        let errors = checked_errors(check);
        assert_eq!(
            errors.first().map(String::as_str),
            Some(WRONG),
            "{check}: {errors:?}"
        );
    }
}

/// Errors of a project whose `main.ouro` has a checked `Handle(str)`, a
/// checked `Box` with fields, and `rest` after them.
fn raise_errors(rest: &str) -> Vec<String> {
    project_errors(&format!(
        "from checks import Checked, Invalid\n\nrecord Handle(str) implements Checked:\n    def check(self) -> None raises Invalid:\n        if self.value == \"\":\n            raise Invalid(message=\"empty\")\n\nrecord Box implements Checked:\n    n: int\n\n    def check(self) -> None raises Invalid:\n        if self.n < 0:\n            raise Invalid(message=\"negative\")\n\n{rest}\n"
    ).replace("\\n", "\n"))
}

#[test]
fn checked_calls_raise() {
    let unhandled = |body: &str| {
        raise_errors(&format!(
            "def main() -> None:\n    n = 1\n    s = \"x\"\n{body}"
        ))
    };
    assert_eq!(unhandled("    b = Box(n=n)\n").len(), 1, "construct");
    assert_eq!(unhandled("    h = Handle(s)\n").len(), 1, "wrap");
    assert_eq!(
        unhandled("    b = Box(n=n)\n    c = replace(b, n=2)\n").len(),
        2,
        "replace"
    );
    let caught = "def main() -> None:\n    n = 1\n    s = \"x\"\n    try:\n        h = Handle(s)\n        b = replace(Box(n=n), n=2)\n    except Invalid:\n        pass\n";
    assert!(
        raise_errors(caught).is_empty(),
        "{:?}",
        raise_errors(caught)
    );
    let declared = "def make(n: int) -> Box raises Invalid:\n    return Box(n=n)\n\n\ndef main() -> None:\n    pass\n";
    assert!(
        raise_errors(declared).is_empty(),
        "{:?}",
        raise_errors(declared)
    );
}

#[test]
fn checked_build_at_top_level_is_an_error() {
    let errors = raise_errors("n = 1\nb = Box(n=n)\n\n\ndef main() -> None:\n    pass\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("top-level"), "{errors:?}");
}

#[test]
fn checked_cannot_build_itself_in_check() {
    let errors = project_errors(
        "from checks import Checked, Invalid\n\nrecord Box implements Checked:\n    n: int\n\n    def check(self) -> None raises Invalid:\n        c = replace(self, n=1)\n\n    def other(self) -> Box raises Invalid:\n        return Box(n=self.n)\n\n\ndef main() -> None:\n    pass\n",
    );
    assert!(
        errors
            .iter()
            .any(|e| e == "`check` can't build a `Box`; it would run itself"),
        "{errors:?}"
    );
    assert_eq!(errors.len(), 1, "{errors:?}");
}

/// The checked-build sites of a `main` body in the `raise_errors` project.
fn const_checks(body: &str) -> (Vec<ConstCheck>, Vec<String>) {
    let src = format!(
        "from checks import Checked, Invalid\n\nrecord Handle(str) implements Checked:\n    def check(self) -> None raises Invalid:\n        if self.value == \"\":\n            raise Invalid(message=\"empty\")\n\nrecord Box implements Checked:\n    n: int\n    high: int = 10\n\n    def check(self) -> None raises Invalid:\n        if self.n < 0:\n            raise Invalid(message=\"negative\")\n\n\ndef main() -> None:\n    n = 1\n{body}"
    );
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| -> Result<String, String> {
        if p == Path::new("/proj/main.ouro") {
            Ok(src.clone())
        } else {
            Err("missing".to_string())
        }
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let errors = a
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.clone())
        .collect();
    (a.typed.const_checks, errors)
}

#[test]
fn literal_checked_builds_are_recorded_and_do_not_raise() {
    let (checks, errors) = const_checks("    h = Handle(\"x\")\n    b = Box(n=-1)\n");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(checks.len(), 2, "{checks:?}");
    assert_eq!(checks[0].name, "Handle");
    assert!(checks[0].defaults.is_empty());
    assert_eq!(checks[1].name, "Box");
    assert_eq!(checks[1].defaults, [("high".to_string(), "10".to_string())]);
}

#[test]
fn non_literal_checked_builds_still_raise() {
    let (checks, errors) = const_checks("    b = Box(n=n)\n    c = replace(Box(n=n), n=1)\n");
    assert!(checks.is_empty(), "{checks:?}");
    assert_eq!(errors.len(), 3, "{errors:?}");
}

#[test]
fn probe_runs_each_constant_build_and_needs_no_main() {
    use std::path::{Path, PathBuf};
    let src = "from checks import Checked, Invalid\n\nrecord Box implements Checked:\n    n: int\n\n    def check(self) -> None raises Invalid:\n        if self.n < 0:\n            raise Invalid(message=\"negative\")\n\n\ndef f(n: int) -> Box raises Invalid:\n    return Box(n=n)\n\n\ndef g() -> int:\n    b = Box(n=-1)\n    return b.n\n"
        .to_string();
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| -> Result<String, String> {
        if p == Path::new("/proj/main.ouro") {
            Ok(src.clone())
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
    let probe = crate::pipeline::codegen::generate_probe(&a.program.tree, &a.typed, &map);
    assert_eq!(probe.sites.len(), 1);
    let rust = &probe.rust;
    assert_eq!(rust.matches("fn __probe_0()").count(), 1, "{rust}");
    assert!(!rust.contains("__probe_1"), "{rust}");
    assert!(rust.contains("::ouro_rt::run_main(__probe_main)"), "{rust}");
    assert!(!rust.contains("f_main"), "{rust}");
    assert!(rust.contains("0 err"), "{rust}");
}

#[test]
fn a_field_default_can_be_any_expression() {
    ok("record Id(int):\n    def unsaved() -> Id:\n        return Id(0)\n\nrecord R:\n    id: Id = Id.unsaved()\n    n: int = 1 + 2\n\ndef f() -> R:\n    return R()\n");
    assert_eq!(
        diags("record R:\n    a: int = \"x\" + \"y\"\n"),
        ["expected `int`, found `str`"]
    );
}

#[test]
fn a_field_default_cant_read_other_fields() {
    assert_eq!(
        diags("record R:\n    a: int\n    b: int = a\n"),
        ["unknown name `a`"]
    );
}

#[test]
fn a_field_default_cant_raise() {
    assert_eq!(
        diags("record E:\n    n: int\n\ndef boom() -> int raises E:\n    raise E(n=1)\n\nrecord R:\n    a: int = boom()\n"),
        ["a field default can't call `boom`, which can raise `E`"]
    );
}

#[test]
fn a_field_and_a_static_method_cant_share_a_name() {
    assert_eq!(
        diags("record R:\n    a: int\n\n    def a() -> int:\n        return 1\n"),
        ["`a` is already declared in `R`"]
    );
}

#[test]
fn a_record_parameter_the_fields_dont_fix_comes_from_the_expected_type() {
    let src = "record Cond[T]:\n    sql: str\n\n    def both(self, other: Cond[T]) -> Cond[T]:\n        return Cond(sql=self.sql + other.sql)\n\n\ndef f() -> Cond[int]:\n    return Cond(sql=\"x\")\n";
    assert!(diags(src).is_empty());
    assert_eq!(
        diags("record Cond[T]:\n    sql: str\n\n\ndef f() -> None:\n    c = Cond(sql=\"x\")\n"),
        ["can't tell what type `T` is in this use of `Cond`"]
    );
}

#[test]
fn a_generic_records_default_takes_the_type_arguments_of_its_construction() {
    use std::path::{Path, PathBuf};
    let src = "record Bag[T]:\n    items: list[T] = []\n\n\ndef main() -> None:\n    b: Bag[int] = Bag()\n    print(len(b.items))\n".to_string();
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |_: &Path| -> Result<String, String> { Ok(src.clone()) };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let rust = crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map);
    assert!(
        rust.contains("pub(crate) fn __default_v_items() -> ::ouro_rt::List<t_T>"),
        "{rust}"
    );
    assert!(
        rust.contains("v_items: crate::m0_main::r_Bag::<i64>::__default_v_items()"),
        "{rust}"
    );
}

const STACK: &str = "record Stack[T](list[T])\n\n\n";

#[test]
fn a_generic_wrapper_infers_its_parameter_from_the_value() {
    let t = crate::pipeline::sema::checker::tests::typed(&format!(
        "{STACK}def f() -> None:\n    s = Stack([1, 2])\n    print(len(s.value))\n"
    ));
    let i = t.res.locals.iter().position(|l| l.name == "s").unwrap();
    assert_eq!(t.local_types[i].to_string(), "Stack[int]");
}

#[test]
fn value_of_a_generic_wrapper_is_its_base_at_the_instance() {
    let t = crate::pipeline::sema::checker::tests::typed(&format!(
        "{STACK}def f(s: Stack[str]) -> None:\n    xs = s.value\n    print(len(xs))\n"
    ));
    let i = t.res.locals.iter().position(|l| l.name == "xs").unwrap();
    assert_eq!(t.local_types[i].to_string(), "list[str]");
}

#[test]
fn an_erased_generic_record_has_a_marker_struct_for_its_methods() {
    let rust = crate::constructs::functions::tests::generated(
        "record Stack[T](list[T]):\n    def size(self) -> int:\n        return len(self.value)\n\n\ndef main() -> None:\n    print(Stack([1]).size())\n",
    );
    assert!(
        rust.contains("pub(crate) struct r_Stack<t_T>(::std::marker::PhantomData<fn() -> t_T>);"),
        "{rust}"
    );
}

#[test]
fn a_suggestion_never_offers_an_underscore_name() {
    let src = "record A:\n    _cent: int\n\n\ndef f() -> None:\n    a = A(cent=1)\n";
    let notes = crate::pipeline::sema::checker::tests::notes(src);
    assert!(
        !notes.iter().any(|n| n.starts_with("did you mean")),
        "{notes:?}"
    );
}
