use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{check_project, ProjectSpec, SourceMap};

fn errors(body: &str) -> Vec<String> {
    let src = format!(
        "from deps import Scope, dependency\nfrom json import Json\nfrom web import Provider, Request\n\n\nrecord Pool:\n    n: int\n\n\nrecord Busy:\n    status: int = 503\n\n\n{body}"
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
    let src = "dependency conn(p: Pool) -> Pool lends raises Busy:\n    if p.n == 0:\n        raise Busy()\n    _ = yield p\n\n\ndef main() -> None:\n    c = provide_conn(Pool(n=1))\n";
    assert_eq!(
        errors(src),
        [
            "`provide_conn` lends a Pool; use `with provide_conn(Pool(n=1)) as pool:`",
            "`provide_conn` can raise `Busy`, which `main` can't pass on",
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

#[test]
fn a_dependency_has_a_provider_with_the_parameters_as_its_needs() {
    let src = "dependency pool(request: Request) -> Pool:\n    return Pool(n=1)\n\n\ndef main() -> None:\n    p: Provider = provider_of_pool\n    n: int = provider_of_pool\n";
    assert_eq!(errors(src), ["expected `int`, found `Provider`"]);
}

#[test]
fn a_lender_has_a_provider() {
    let src = "dependency conn(p: Pool) -> Pool lends:\n    _ = yield p\n\n\ndef main() -> None:\n    p: Provider = provider_of_conn\n";
    assert_eq!(errors(src), Vec::<String>::new());
}

#[test]
fn each_raised_error_becomes_a_response_whatever_its_shape() {
    let src = "record Denied implements Json:\n    reason: str\n    status: int = 401\n\n\nrecord Gone:\n    status: int = 410\n\n\nrecord Broken:\n    why: str\n\n\ndependency user(request: Request) -> Pool raises Denied | Gone | Broken:\n    if len(request.path) == 1:\n        raise Denied(reason=\"no\")\n    if len(request.path) == 2:\n        raise Gone()\n    if len(request.path) == 3:\n        raise Broken(why=\"x\")\n    return Pool(n=1)\n\n\ndef main() -> None:\n    p: Provider = provider_of_user\n";
    assert_eq!(errors(src), Vec::<String>::new());
}

#[test]
fn a_dependency_declares_nothing_called_like_it() {
    let src = "dependency me(request: Request) -> Pool:\n    return Pool(n=1)\n\n\ndef count(me: Pool) -> int:\n    return me.n\n\n\ndef main() -> None:\n    p: Pool = provide_me(Request(method=\"GET\", path=\"/\", body=\"\", headers=[]))\n";
    assert_eq!(errors(src), Vec::<String>::new());
}
