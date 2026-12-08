use crate::pipeline::ast::*;
use crate::pipeline::parser::tests::*;

fn body_of(src: &str) -> Vec<Stmt> {
    let m = parse_ok(src);
    m.decls[0].body.as_ref().unwrap().stmts.clone()
}

#[test]
fn lends_signature() {
    let m = parse_ok("def f() -> int lends raises E:\n    yield 1\n");
    let d = &m.decls[0];
    assert!(d.lends.is_some());
    assert!(d.raises.is_some());
    let m = parse_ok("def f() -> int:\n    return 1\n");
    assert!(m.decls[0].lends.is_none());
}

#[test]
fn lends_fn_type() {
    let m = parse_ok("def f(g: fn(int) -> str lends) -> None:\n    pass\n");
    let p = &m.decls[0].params.as_ref().unwrap()[0];
    let TypeExprKind::Fn { lends, .. } = &p.ty.as_ref().unwrap().kind else {
        panic!()
    };
    assert!(lends.is_some());
}

#[test]
fn yield_forms() {
    let s = body_of("def f() -> int lends:\n    yield 1\n    r = yield 2\n    _ = yield 3\n");
    assert!(matches!(&s[0].kind, StmtKind::Yield { target: None, .. }));
    assert!(matches!(
        &s[1].kind,
        StmtKind::Yield {
            target: Some(BindTarget::Name(_)),
            ..
        }
    ));
    assert!(matches!(
        &s[2].kind,
        StmtKind::Yield {
            target: Some(BindTarget::Discard(_)),
            ..
        }
    ));
}

#[test]
fn with_forms() {
    let s = body_of(
        "def f() -> None:\n    with g(1) as x:\n        pass\n    with g(2) as _:\n        pass\n",
    );
    assert!(matches!(
        &s[0].kind,
        StmtKind::With {
            name: BindTarget::Name(_),
            ..
        }
    ));
    assert!(matches!(
        &s[1].kind,
        StmtKind::With {
            name: BindTarget::Discard(_),
            ..
        }
    ));
}

/// Warnings the checker gives for `src`.
fn warnings(src: &str) -> Vec<String> {
    use crate::driver::diag::Diagnostic;
    use crate::driver::span::FileId;
    let out = crate::pipeline::parser::parse(FileId(0), src);
    let (_, sema) = crate::pipeline::sema::analyze(&out.module, src, &[]);
    sema.into_iter()
        .filter(|d| !Diagnostic::is_error(d))
        .map(|d| d.message)
        .collect()
}

#[test]
fn unused_with_name_warns_but_underscore_does_not() {
    let head = "def number() -> int lends:\n    yield 1\n\n";
    let used = format!("{head}def main() -> None:\n    with number() as n:\n        print(n)\n");
    assert!(warnings(&used).is_empty());
    let unused = format!("{head}def main() -> None:\n    with number() as n:\n        print(1)\n");
    assert_eq!(warnings(&unused), ["`n` is never used"]);
    let discard = format!("{head}def main() -> None:\n    with number() as _:\n        print(1)\n");
    assert!(warnings(&discard).is_empty());
}

fn generated(src: &str) -> String {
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
    crate::pipeline::codegen::generate(&a.program.module, &a.typed, &map)
}

#[test]
fn lending_def_lowers_to_a_borrower_parameter() {
    let rust = generated(
        "def f(n: int) -> int lends:\n    r = yield n\n    print(\"done\")\n\n\ndef g(n: int) -> int lends:\n    return f(n)\n\n\ndef main() -> None:\n    pass\n",
    );
    assert!(
        rust.contains("v_n: i64, __with: &mut dyn ::std::ops::FnMut(i64) -> ::std::result::Result<(), crate::__Raised>) -> ::std::result::Result<(), crate::__Raised>"),
        "{rust}"
    );
    assert!(rust.contains("__lent = __with(v_n.clone());"), "{rust}");
    assert!(rust.contains("let v_r = if __lent.is_ok()"), "{rust}");
    assert!(
        rust.contains("return crate::m0_main::f_f(v_n.clone(), __with);"),
        "{rust}"
    );
    assert!(!rust.contains("'__tail"), "{rust}");
}

#[test]
fn a_lender_that_can_trap_takes_the_location_of_its_with() {
    let rust = generated(
        "from orm import connect, transaction\n\n\ndef main() -> None:\n    with transaction(connect(\":memory:\")) as tx:\n        pass\n",
    );
    assert!(
        rust.contains("pub(crate) fn f_transaction(v_db: ::ouro_rt::rust::Connection, __loc: &::ouro_rt::Loc, __with:"),
        "{rust}"
    );
    assert!(rust.contains("f_begin_at(v_db.clone(), __loc)"), "{rust}");
    let with = rust
        .lines()
        .find(|l| l.contains("f_transaction(__t"))
        .expect("the with");
    assert!(with.contains("line: 5, col: 10 }, &mut |v_tx"), "{with}");
}
