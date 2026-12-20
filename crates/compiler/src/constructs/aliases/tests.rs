use crate::pipeline::sema::checker::tests::{diags, ok, REC};

#[test]
fn aliases_check() {
    ok(&format!(
        "{REC}def f(c: Cents) -> int:\n    x: int = c\n    return x\n"
    ));
    assert_eq!(
        diags("type A = B\ntype B = A\n"),
        ["the type alias `A` refers to itself"]
    );
    assert_eq!(
        diags("type A = int\n\ndef f() -> int:\n    return A(1)\n"),
        ["`A` is a type alias for `int`, so it can't be called"]
    );
    assert_eq!(diags("type A = Nope\n"), ["unknown type `Nope`"]);
}
