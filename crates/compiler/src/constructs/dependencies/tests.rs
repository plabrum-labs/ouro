use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{check_project, ProjectSpec, SourceMap};

fn errors(body: &str) -> Vec<String> {
    let src = format!(
        "from deps import Scope, dependency\n\n\nrecord Pool:\n    n: int\n\n\nrecord Busy:\n    status: int = 503\n\n\n{body}"
    );
    let main = PathBuf::from("/proj/main.ouro");
    let texts = HashMap::from([(main.clone(), src)]);
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| texts.get(p).cloned().ok_or_else(|| "missing".to_string());
    check_project(&mut SourceMap::new(), &spec, &read)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect()
}

#[test]
fn a_dependency_is_a_function_that_keeps_lends_and_raises() {
    let src = "dependency conn(p: Pool) -> Pool lends raises Busy:\n    if p.n == 0:\n        raise Busy()\n    _ = yield p\n\n\ndef main() -> None:\n    c = conn(Pool(n=1))\n";
    assert_eq!(
        errors(src),
        [
            "`conn` lends a Pool; use `with conn(Pool(n=1)) as pool:`",
            "`conn` can raise `Busy`, which `main` can't pass on",
        ]
    );
}

#[test]
fn a_dependency_declares_its_scope_as_a_constant() {
    let src = "dependency pool(scope=Scope.App) -> Pool:\n    return Pool(n=4)\n\n\ndependency plain() -> Pool:\n    return Pool(n=1)\n\n\ndef main() -> None:\n    a: Scope = scope_of_pool\n    b: int = scope_of_plain\n";
    assert_eq!(errors(src), ["expected `int`, found `Scope`"]);
}

#[test]
fn a_dependency_needs_a_return_type() {
    let src = "dependency pool():\n    pass\n";
    assert_eq!(errors(src), ["a dependency needs a return type"]);
}

#[test]
fn scope_must_be_a_case_of_scope() {
    let src = "dependency pool(scope=App) -> Pool:\n    return Pool(n=1)\n";
    assert_eq!(
        errors(src),
        ["`scope=` must be `Scope.App` or `Scope.Request`"]
    );
}

#[test]
fn every_parameter_needs_a_type() {
    let src = "dependency pool(x) -> Pool:\n    return Pool(n=1)\n";
    assert_eq!(errors(src), ["the parameter `x` needs a type"]);
}
