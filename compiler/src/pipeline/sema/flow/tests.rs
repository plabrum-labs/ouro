use super::*;
use crate::driver::span::FileId;
use crate::pipeline::parser::parse;

fn body_flow(src: &str) -> Flow {
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let decl = crate::pipeline::tree::v::DeclParts(&out.tree[0]);
    block_flow(decl.body().unwrap(), &HashSet::new())
}

#[test]
fn flows() {
    assert_eq!(body_flow("def f() -> int:\n    return 1\n"), Flow::Exits);
    assert_eq!(body_flow("def f() -> None:\n    pass\n"), Flow::Falls);
    let src = "\
def f(n: int) -> int:
    if n > 0:
        return 1
    elif n < 0:
        return 2
    else:
        return 3
";
    assert_eq!(body_flow(src), Flow::Exits);
    let src = "\
def f(n: int) -> int:
    if n > 0:
        return 1
    elif n < 0:
        return 2
";
    assert_eq!(body_flow(src), Flow::Falls);
}
