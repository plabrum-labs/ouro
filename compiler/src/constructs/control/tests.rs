use crate::driver::span::FileId;
use crate::pipeline::ast::*;
use crate::pipeline::parser::parse;
use crate::pipeline::sema::checker::tests::*;

#[test]
fn bad_if_condition_keeps_block() {
    let src = "def f(x: int) -> int:\n    if x < < 1:\n        return 1\n    return 2\n";
    let out = parse(FileId(0), src);
    assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
    let stmts = &out.module.decls[0].body.as_ref().unwrap().stmts;
    let StmtKind::If { branches, .. } = &stmts[0].kind else {
        panic!()
    };
    assert!(matches!(branches[0].cond.kind, ExprKind::Error));
    assert!(matches!(
        branches[0].body.stmts[0].kind,
        StmtKind::Return(Some(_))
    ));
}

#[test]
fn returns() {
    assert_eq!(
        diags("def f() -> None:\n    return 1\n"),
        ["`f` returns `None`, so this `return` can't have a value"]
    );
    ok("def f() -> None:\n    return None\n");
    ok("def f() -> None:\n    return print(1)\n");
    ok("def f(n: int) -> None:\n    if n > 0:\n        return\n    print(n)\n");
    assert_eq!(
        diags("def f() -> int:\n    return\n"),
        ["this `return` needs a value"]
    );
    assert_eq!(
        diags("def f(n: int) -> int:\n    if n > 0:\n        return 1\n"),
        ["missing `return`: `f` must return `int` on every path"]
    );
    assert_eq!(
        diags("def f() -> int:\n    pass\n"),
        ["missing `return`: `f` must return `int` on every path"]
    );
    ok("def f(n: int) -> int:\n    if n > 0:\n        return 1\n    else:\n        return 2\n");
    assert_eq!(
            diags("def f(n: int) -> int:\n    if n > 0:\n        return 1\n    else:\n        return 2\n    print(n)\n"),
            ["unreachable code"]
        );
    // Only the first unreachable statement of a block is reported.
    assert_eq!(
        diags("def f() -> int:\n    return 1\n    print(1)\n    print(2)\n"),
        ["unreachable code"]
    );
}
