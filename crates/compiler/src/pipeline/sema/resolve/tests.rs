use super::*;
use crate::driver::span::FileId;
use crate::pipeline::parser::parse;

fn run(src: &str) -> (Resolution, Vec<String>) {
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let mut program = Program::single(FileId(0), "main", out.tree);
    assert!(crate::constructs::macros::expand(&mut program, None, None).is_empty());
    let (res, diags) = resolve(&program);
    (res, diags.into_iter().map(|d| d.message).collect())
}

#[test]
fn sibling_branches_may_bind_the_same_name() {
    let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
        return y
    elif n < 0:
        y = 2
        return y
    else:
        y = 3
        return y
";
    let (_, diags) = run(src);
    assert!(diags.is_empty(), "{diags:?}");
}

#[test]
fn names_bound_in_a_block_do_not_escape_it() {
    let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
    return y
";
    let (_, diags) = run(src);
    assert_eq!(diags, ["unknown name `y`"]);
    // ...but the name may be bound again after the block.
    let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
    y = 2
    return y
";
    assert!(run(src).1.is_empty());
}

#[test]
fn shadowing_is_an_error() {
    let src = "\
def g() -> None:
    pass

def f(n: int) -> None:
    n = 1
    g = 2
    str = 3
    a = 1
    if True:
        a = 2
";
    let (_, diags) = run(src);
    assert_eq!(
        diags,
        [
            "`n` is already bound",
            "`g` is already defined as a function",
            "`str` is already defined as a built-in type",
            "`a` is already bound",
        ]
    );
}

#[test]
fn duplicates() {
    let src = "\
def f(a: int, a: int) -> None:
    pass

def f() -> None:
    pass

def replace() -> None:
    pass
";
    let (_, diags) = run(src);
    assert_eq!(
        diags,
        [
            "a function named `f` is already defined",
            "`replace` is already defined as a built-in function",
            "duplicate parameter `a`",
        ]
    );
}

#[test]
fn uses_resolve_to_the_right_thing() {
    let src = "\
def f(n: int) -> int:
    m = n
    return f(m) + replace(n)
";
    let (res, diags) = run(src);
    assert!(diags.is_empty());
    let mut uses: Vec<_> = res
        .uses
        .iter()
        .filter(|(s, _)| s.file == FileId(0))
        .collect();
    uses.sort_by_key(|(s, _)| s.start);
    let kinds: Vec<String> = uses
        .iter()
        .map(|(_, r)| match r {
            Res::Local(id) => format!("local {}", res.local(*id).name),
            Res::Func(f) => format!("func {}", f.0),
            Res::Builtin(b) => format!("builtin {}", b.name()),
            Res::Type(t) => format!("type {}", t.0),
            Res::Value(f) => format!("value {}", f.0),
            Res::Ctor(d, i) => format!("ctor {}.{}", d.0, i),
        })
        .collect();
    assert_eq!(
        kinds,
        ["local n", "func 0", "local m", "builtin replace", "local n"]
    );
}

#[test]
fn comprehension_scopes() {
    // Names don't escape, so siblings may reuse them; later clauses and
    // the element see earlier names.
    let src = "\
def f(xs: list[int]) -> list[int]:
    a = [x + y for x in xs for y in [x] if y > 0]
    b = [x for x in xs]
    return a + b + [0 for _ in xs for _ in xs]
";
    assert!(run(src).1.is_empty(), "{:?}", run(src).1);
    // The first iterable is outside the comprehension's scope.
    let (_, diags) = run("def f() -> list[int]:\n    return [x for x in x]\n");
    assert_eq!(diags, ["unknown name `x`"]);
    // No shadowing, and nothing escapes.
    let (_, diags) = run("def f(x: list[int]) -> list[int]:\n    return [x for x in x]\n");
    assert_eq!(diags, ["`x` is already bound"]);
    let (_, diags) =
        run("def f(xs: list[int]) -> list[int]:\n    return [x for x in xs for x in xs]\n");
    assert_eq!(diags, ["`x` is already bound"]);
    let (_, diags) = run("def f(xs: list[int]) -> int:\n    ys = [x for x in xs]\n    return x\n");
    assert_eq!(diags, ["unknown name `x`"]);
}

#[test]
fn suggestions() {
    assert_eq!(did_you_mean("fod", ["food", "bar"]), Some("food".into()));
    assert_eq!(did_you_mean("true", ["True", "False"]), Some("True".into()));
    assert_eq!(did_you_mean("xyz", ["food"]), None);
    assert_eq!(did_you_mean("ab", ["ac", "ad"]), None);
}
