use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{check_project, ProjectSpec, SourceMap};

const PRELUDE: &str = "from deps import Scope, dependency\nfrom json import Json\nfrom web import Provider, Request, detail, router\n\n\nrecord Pool:\n    n: int\n\n\nrecord Busy:\n    status: int = 503\n\n\nrecord Item implements Json:\n    n: int\n\n\ndetail get_item:\n    def run(dep: Item) -> Item:\n        return dep\n\n\n";

fn messages(body: &str, errors: bool) -> Vec<String> {
    let src = format!("{PRELUDE}{body}");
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
        .filter(|d| d.is_error() == errors)
        .map(|d| d.message)
        .collect()
}

const ROUTED: &str = "router app(routes=[get_item], dependencies=[dep])\n";

fn routed(dependency: &str) -> Vec<String> {
    errors(&format!("{dependency}\n\n\n{ROUTED}"))
}

fn errors(body: &str) -> Vec<String> {
    messages(body, true)
}

#[test]
fn the_functions_a_dependency_makes_are_not_reported_unused() {
    let src =
        "dependency dep() -> Item:\n    return Item(n=1)\n\n\ndef main() -> None:\n    pass\n";
    assert_eq!(messages(src, false), Vec::<String>::new());
}

#[test]
fn a_dependency_is_a_function_that_keeps_lends_and_raises() {
    let src = "dependency dep(request: Request) -> Item lends raises Busy:\n    if len(request.path) == 0:\n        raise Busy()\n    _ = yield Item(n=1)\n";
    assert_eq!(routed(src), Vec::<String>::new());
}

#[test]
fn a_dependency_declares_its_scope() {
    let src = "dependency pool(scope=Scope.App) -> Item:\n    return Item(n=4)\n\n\ndependency plain() -> Item:\n    return Item(n=1)\n\n\nrouter a(path=\"/a\", routes=[get_item], dependencies=[plain])\n\n\nrouter b(path=\"/b\", routes=[get_item], dependencies=[pool])\n";
    assert_eq!(
        errors(src),
        ["app-scoped dependencies go on the app router, the `router` without `path`"]
    );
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
    let src = "dependency dep(request: Request) -> Item:\n    return Item(n=1)\n\n\nrouter app(routes=[get_item], dependencies=[dep])\n\n\ndef main() -> None:\n    pass\n";
    let rust = crate::constructs::lending::tests::generated(&format!("{PRELUDE}{src}"));
    assert!(rust.contains("v_needs: ::ouro_rt::List::<::ouro_rt::Str>::from_vec(::std::vec![::ouro_rt::Str::from(\"request\")]), v_app: false"), "{rust}");
}

#[test]
fn a_lender_has_a_provider() {
    let src = "dependency dep(request: Request) -> Item lends:\n    _ = yield Item(n=1)";
    assert_eq!(routed(src), Vec::<String>::new());
}

#[test]
fn each_raised_error_becomes_a_response_whatever_its_shape() {
    let src = "record Denied implements Json:\n    reason: str\n    status: int = 401\n\n\nrecord Gone:\n    status: int = 410\n\n\nrecord Broken:\n    why: str\n\n\ndependency dep(request: Request) -> Item raises Denied | Gone | Broken:\n    if len(request.path) == 1:\n        raise Denied(reason=\"no\")\n    if len(request.path) == 2:\n        raise Gone()\n    if len(request.path) == 3:\n        raise Broken(why=\"x\")\n    return Item(n=1)";
    assert_eq!(routed(src), Vec::<String>::new());
}

#[test]
fn a_dependency_declares_nothing_called_like_it() {
    let src = "dependency dep(request: Request) -> Item:\n    return Item(n=1)\n\n\ndef count(dep: Item) -> int:\n    return dep.n";
    assert_eq!(routed(src), Vec::<String>::new());
}
