use crate::driver::span::{FileId, Span};
use crate::pipeline::parser::parse;
use crate::pipeline::parser::tests::*;
use crate::pipeline::sema::checker::tests::*;
use crate::pipeline::sema::typed::Typed;
use crate::pipeline::tree::v;

#[test]
fn parses_except_clauses() {
    let src = "def f(x: int | None) -> int:\n    a = g(x) except:\n        return 0\n    b = g(x) except err:\n        return 1\n    c = g(x) except: return 2\n    return a + b + c\n";
    let m = parse_ok(src);
    let stmts = body_of(&m, 0);
    let ex = |i: usize| match stmts[i] {
        v::Stmt::Let(l) => l.except().expect("an except clause"),
        _ => panic!("not a binding"),
    };
    assert!(ex(0).binding().is_none());
    assert_eq!(ex(1).binding().unwrap().text(), "err");
    assert_eq!(ex(2).block().stmts().len(), 1);
    assert!(matches!(
        ex(2).block().stmts().next().unwrap(),
        v::Stmt::Return(r) if r.value().is_some()
    ));
    // A `try` is still an error, but `except` after a value is a clause.
    assert_eq!(
        messages("def f() -> int:\n    x = g() except\n    return x\n"),
        ["expected `:` after `except`, found the end of the line"]
    );
}

#[test]
fn raises_raise_and_try() {
    let src = "def f(x: int) -> int | None raises A | B:\n    try:\n        raise A(1)\n    except A(v) if v > 0: return 1\n    except:\n        raise\n    return None\n";
    let m = parse_ok(src);
    let d = v::DeclParts(&m[0]);
    let r = d.raises().expect("a raises clause");
    assert_eq!(r.types().len(), 2);
    assert!(matches!(d.ret().unwrap(), v::TypeExpr::TUnion(_)));
    let v::Stmt::Try(t) = body_of(&m, 0)[0] else {
        panic!("not a try");
    };
    let raise = |b: v::Block| match b.stmts().next().unwrap() {
        v::Stmt::Raise(r) => Some(r.value().is_some()),
        _ => None,
    };
    assert_eq!(raise(t.body()), Some(true));
    let arms: Vec<v::ExceptArm> = t.arms().collect();
    assert_eq!(arms.len(), 2);
    assert!(arms[0].guard().is_some() && arms[0].pattern().is_some());
    assert!(arms[1].pattern().is_none());
    assert_eq!(raise(arms[1].body()), Some(false));
    assert_eq!(
        messages("def f() -> int:\n    try:\n        pass\n    return 1\n"),
        ["`try` needs at least one `except` clause"]
    );
}

#[test]
fn checks_except_clauses() {
    let find = "record Oops:\n    message: str\n\ndef find(n: int) -> str | None:\n    return None\n\ndef parse(s: str) -> int raises Oops:\n    if s == \"\":\n        raise Oops(message=s)\n    return 1\n\n";
    ok(&format!(
        "{find}def f() -> str:\n    s = find(1) except:\n        return \"none\"\n    return s\n"
    ));
    ok(&format!(
        "{find}def f() -> str:\n    s = find(1) except: return \"none\"\n    return s\n"
    ));
    ok(&format!("{find}def f(s: str) -> int raises Oops:\n    n = parse(s) except e:\n        raise e\n    return n + 1\n"));
    // The bound value has the success type.
    assert_eq!(
        diags(&format!(
            "{find}def f() -> int:\n    s = find(1) except: return 0\n    return s\n"
        )),
        ["expected `int`, found `str`"]
    );
    // The error has the error type.
    assert_eq!(
            diags(&format!("{find}def f(s: str) -> int:\n    n = parse(s) except e:\n        return e\n    return n\n")),
            ["expected `int`, found `Oops`"]
        );
    // The block must leave the function.
    assert_eq!(
        diags(&format!(
            "{find}def f() -> str:\n    s = find(1) except:\n        print(1)\n    return s\n"
        )),
        ["the `except` block must leave the function"]
    );
    // A name for an optional's `None` is an error.
    assert_eq!(
        diags(&format!(
            "{find}def f() -> str:\n    s = find(1) except e:\n        return \"\"\n    return s\n"
        )),
        ["`except` on a `T | None` has no error to name"]
    );
    assert_eq!(
        diags("def f(n: int) -> int:\n    x = n except:\n        return 0\n    return x\n"),
        ["`except` needs a call that can raise or a `T | None`, but this is `int`"]
    );
    // An annotation checks the success type.
    ok(&format!("{find}def f() -> str | None:\n    s: str | None = find(1) except: return None\n    return s\n"));
    // `_` ignores the error.
    ok(&format!(
        "{find}def f(s: str) -> int:\n    n = parse(s) except _:\n        return 0\n    return n\n"
    ));
    // A call that can raise is a fine statement only if it returns `None`.
    assert_eq!(
        diags(&format!(
            "{find}def f() -> None raises Oops:\n    parse(\"1\")\n"
        )),
        ["the result of this call is not used"]
    );
}

#[test]
fn raises_and_propagation() {
    errs_ok("def f() -> int raises Oops:\n    return boom(1)\n");
    errs_ok("def f() -> int raises Oops:\n    return boom(1) + boom(2)\n");
    errs_ok("def f() -> str raises Oops:\n    return f\"{boom(1)}\"\n");
    errs_ok("def f(b: bool) -> int raises Oops:\n    return boom(1) if b else 0\n");
    errs_ok("def f() -> None raises Oops:\n    _ = boom(1)\n");
    errs_ok("def f() -> None raises Oops:\n    raise Oops(message=\"a\")\n");
    // undeclared
    assert_eq!(
        errs("def f() -> int:\n    return boom(1)\n"),
        ["`boom` can raise `Oops`, which `f` doesn't declare"]
    );
    assert_eq!(
        errs("def f() -> int:\n    return multi(1)\n"),
        ["`multi` can raise `Bad` and `Oops`, which `f` doesn't declare"]
    );
    assert_eq!(
        errs("def f() -> None:\n    raise Oops(message=\"a\")\n"),
        ["`f` doesn't declare `raises Oops`"]
    );
    assert_eq!(
        errs("def main() -> None:\n    x = boom(1)\n    print(x)\n"),
        ["`boom` can raise `Oops`, which `main` can't pass on"]
    );
    assert_eq!(
        errs("def main() -> None:\n    raise Oops(message=\"a\")\n"),
        ["`main` can't raise"]
    );
    assert_eq!(
        errs("def main() -> None raises Oops:\n    print(1)\n"),
        ["`main` can't raise"]
    );
    // exactness
    assert_eq!(
        errs("def f() -> int raises Oops:\n    return 1\n"),
        ["`f` declares `raises Oops`, but nothing in it raises `Oops`"]
    );
    assert_eq!(
        errs("def f() -> int raises Oops | Bad:\n    return boom(1)\n"),
        ["`f` declares `raises Bad`, but nothing in it raises `Bad`"]
    );
    // type validity
    assert_eq!(
        errs("def f() -> int raises int:\n    return 1\n"),
        ["`int` can't be raised"]
    );
    assert_eq!(
        errs("def f() -> int raises Oops | Oops:\n    return boom(1)\n"),
        ["`Oops` is listed twice in `raises`"]
    );
    assert_eq!(
        errs("def f() -> None:\n    raise \"x\"\n"),
        ["`str` can't be raised"]
    );
    assert_eq!(
        diags("record P[T]:\n    v: T\ndef f[T](x: T) -> int raises P[T]:\n    return 1\n"),
        ["`f` declares `raises P[T]`, but nothing in it raises `P[T]`"]
    );
    assert_eq!(
        errs("record P[T]:\n    v: T\ndef f() -> int raises P[int] | P[int]:\n    raise P(v=1)\n"),
        ["`P[int]` is listed twice in `raises`"]
    );
    assert_eq!(
        diags("record R:\n    v: int\n    property p(self) -> int raises R:\n        return 1\n"),
        ["a property can't raise"]
    );
    // top-level values
    assert_eq!(
        errs("X = boom(1)\n"),
        ["a top-level value can't call `boom`, which can raise `Oops`"]
    );
}

#[test]
fn try_except_rules() {
    // full coverage by type, case, or wildcard
    errs_ok("def f() -> int:\n    try:\n        return boom(1)\n    except Oops as e:\n        return len(e.message)\n");
    errs_ok("def f() -> int:\n    try:\n        return boom(1)\n    except:\n        return 0\n");
    errs_ok("def f() -> int:\n    try:\n        return boom(1)\n    except e:\n        return len(e.message)\n");
    errs_ok("def f() -> int:\n    try:\n        return multi(1)\n    except Oops:\n        return 0\n    except NotFound(id=i):\n        return i\n    except Locked | Gone:\n        return 2\n");
    // partially handled passes up; undeclared is an error with a note
    assert_eq!(
            errs("def f() -> int:\n    try:\n        return multi(1)\n    except Oops:\n        return 0\n    except NotFound(id=i):\n        return i\n"),
            ["`multi` can raise `Bad`, which `f` doesn't declare"]
        );
    errs_ok("def f() -> int raises Bad:\n    try:\n        return multi(1)\n    except Oops:\n        return 0\n    except NotFound(id=i):\n        return i\n");
    // bare raise
    errs_ok("def f() -> int raises Oops:\n    try:\n        return boom(1)\n    except Oops:\n        raise\n");
    assert_eq!(
        errs("def f() -> int raises Oops:\n    raise\n"),
        ["a bare `raise` only works inside an `except` block"]
    );
    // handler errors go outward
    errs_ok("def f() -> int raises Oops:\n    try:\n        return boom(1)\n    except Oops:\n        return boom(2)\n");
    assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Oops:\n        return boom(2)\n"),
            ["`boom` can raise `Oops`, which `f` doesn't declare"]
        );
    // nothing raises
    assert_eq!(
        errs("def f() -> int:\n    try:\n        return 1\n    except:\n        return 0\n"),
        ["nothing in this `try` can raise"]
    );
    // pattern errors
    assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Bad:\n        return 0\n"),
            ["`Bad` is never raised in this `try`"]
        );
    assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Missing:\n        return 0\n"),
            ["no error raised in this `try` has a case `Missing`"]
        );
    assert_eq!(
            errs("def g() -> int raises Bad | Other:\n    if 1 > 0:\n        raise Bad.Gone\n    raise Other.Weird\n\ndef f() -> int:\n    try:\n        return g()\n    except Locked:\n        return 0\n    except _:\n        return 1\n"),
            ["`Locked` is a case of both `Bad` and `Other`"]
        );
    assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Oops:\n        return 0\n    except:\n        return 1\n"),
            ["this `except` can never run"]
        );
    assert_eq!(
        errs(
            "def f() -> int:\n    try:\n        return multi(1)\n    except e:\n        return 0\n"
        ),
        ["`e` would be `Bad` or `Oops`; a name can hold only one type"]
    );
    assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except (Oops, Oops):\n        return 0\n"),
            ["an `except` pattern must match an error: a type, one of its cases, or `_`"]
        );
}

#[test]
fn one_line_except_on_raising_calls() {
    errs_ok(
        "def f() -> int raises Oops:\n    n = boom(1) except e:\n        raise e\n    return n\n",
    );
    errs_ok("def f() -> int:\n    n = boom(1) except:\n        return 0\n    return n\n");
    errs_ok("def f() -> int:\n    n = multi(1) except _:\n        return 0\n    return n\n");
    assert_eq!(
        errs("def f() -> int:\n    n = multi(1) except e:\n        return 0\n    return n\n"),
        ["`e` would be `Bad` or `Oops`; a name can hold only one type"]
    );
    assert_eq!(
        errs("def f() -> int:\n    n = boom(1) except:\n        print(1)\n    return n\n"),
        ["the `except` block must leave the function"]
    );
    // errors take precedence over the optional
    errs_ok("def opt(n: int) -> int | None raises Oops:\n    raise Oops(message=\"x\")\n\ndef f() -> int:\n    a = opt(1) except: return 0\n    b = a except: return 1\n    return b\n");
    // a bare raise doesn't work in the handler of a None
    assert_eq!(
            errs("def g(x: int | None) -> int raises Oops:\n    v = x except:\n        raise\n    return v\n"),
            ["a bare `raise` only works inside an `except` block"]
        );
}

const RULES: &str = "record Bad:\n    what: str\n\nrecord Fail:\n    why: str\n\ncontract Rule[S, E]:\n    def check(s: S) -> bool raises E | Bad\n\nmodule Strict implements Rule[int, Fail]:\n    def check(s: int) -> bool raises Fail | Bad:\n        if s > 0:\n            raise Fail(why=\"x\")\n        raise Bad(what=\"x\")\n\nmodule Calm implements Rule[int, None]:\n    def check(s: int) -> bool raises Bad:\n        raise Bad(what=\"x\")\n\nmodule Same implements Rule[int, Bad]:\n    def check(s: int) -> bool raises Bad:\n        raise Bad(what=\"x\")\n\ndef run[S, E](r: Rule[S, E], x: S) -> bool raises E | Bad:\n    return r.check(x)\n\n";

fn typed_of(src: &str) -> Typed {
    let out = parse(FileId(0), src);
    let syntax: Vec<Span> = out.diagnostics.iter().map(|d| d.span).collect();
    crate::pipeline::sema::analyze(&out.tree, src, &syntax).0
}

fn raised(src: &str, needle: &str) -> Option<Vec<String>> {
    let at = src.find(needle).unwrap();
    let t = typed_of(src);
    t.raising_calls
        .iter()
        .find(|(sp, _)| sp.start == at)
        .map(|(_, v)| v.iter().map(|x| x.to_string()).collect())
}

#[test]
fn error_parameter_sets_substitute_and_dedupe() {
    // `E | Bad` at `E := Fail` has both; at `E := Bad` it has one.
    let src = format!("{RULES}def a(x: int) -> bool raises Fail | Bad:\n    return run(Strict, x)\n\ndef b(x: int) -> bool raises Bad:\n    return run(Same, x)\n");
    ok(&src);
    assert_eq!(raised(&src, "run(Strict, x)").unwrap(), ["Fail", "Bad"]);
    assert_eq!(raised(&src, "run(Same, x)").unwrap(), ["Bad"]);
    // `E := None` leaves `Bad` and records no silent call here.
    let src = format!("{RULES}def c(x: int) -> bool raises Bad:\n    return run(Calm, x)\n");
    ok(&src);
    assert_eq!(raised(&src, "run(Calm, x)").unwrap(), ["Bad"]);
}

#[test]
fn error_parameter_none_makes_a_silent_call() {
    let src = "record Fail:\n    why: str\n\ncontract Rule[S, E]:\n    def check(s: S) -> bool raises E\n\nmodule Calm implements Rule[int, None]:\n    def check(s: int) -> bool:\n        return True\n\ndef run[S, E](r: Rule[S, E], x: S) -> bool raises E:\n    return r.check(x)\n\ndef main() -> None:\n    print(run(Calm, 1))\n";
    ok(src);
    let at = src.find("run(Calm, 1)").unwrap();
    let t = typed_of(src);
    assert!(t.silent_calls.iter().any(|sp| sp.start == at));
    assert!(!t.raising_calls.keys().any(|sp| sp.start == at));
}

#[test]
fn generic_error_type_listed_twice() {
    assert_eq!(
        errs("record P[T]:\n    v: T\ndef f() -> int raises P[int] | P[int]:\n    raise P(v=1)\n"),
        ["`P[int]` is listed twice in `raises`"]
    );
    // Different instantiations are different types.
    errs_ok("record P[T]:\n    v: T\ndef f(b: bool) -> int raises P[int] | P[str]:\n    if b:\n        raise P(v=1)\n    raise P(v=\"x\")\n");
}

#[test]
fn call_on_type_parameter_raises_what_the_hook_raises() {
    let src = "record Bad:\n    n: int\n\ncontract Dec:\n    def dec(text: str) -> Self raises Bad\n\ndef f[V: Dec](t: str) -> V:\n    return V.dec(t)\n";
    assert_eq!(
        diags(src),
        ["`V.dec` can raise `Bad`, which `f` doesn't declare"]
    );
}

#[test]
fn catching_a_raised_type_that_isnt_imported_says_to_import_it() {
    let lib = "record Gone:\n    status: int = 410\n\n\ndef fetch() -> int raises Gone:\n    raise Gone()\n";
    let main = "from lib import fetch\n\n\ndef main() -> None:\n    try:\n        print(fetch())\n    except Gone:\n        pass\n";
    let entry = std::path::PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: "/proj".into(),
        files: vec![entry.clone()],
        entry: Some(entry),
    };
    let read = |p: &std::path::Path| match p.file_name().and_then(|n| n.to_str()) {
        Some("main.ouro") => Ok(main.to_string()),
        Some("lib.ouro") => Ok(lib.to_string()),
        _ => Err("missing".to_string()),
    };
    let found = crate::check_project(&mut crate::SourceMap::new(), &spec, &read);
    let got: Vec<_> = found.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(got, ["`Gone` isn't imported"]);
}
