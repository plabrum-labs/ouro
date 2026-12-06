use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::pipeline::parser::tests::parse_ok;
use crate::{check_project, ProjectSpec, SourceMap};

/// The error messages of a one-file project.
fn errors(src: &str) -> Vec<String> {
    let main = PathBuf::from("/proj/main.ouro");
    let texts: HashMap<PathBuf, String> = HashMap::from([(main.clone(), src.to_string())]);
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| -> Result<String, String> {
        texts.get(p).cloned().ok_or_else(|| "missing".to_string())
    };
    check_project(&mut SourceMap::new(), &spec, &read)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect()
}

const HEAD: &str = "from deps import dependency, Scope\nfrom json import Json\n\n\nrecord Pool:\n    n: int\n\n\nrecord Busy implements Json:\n    status: int = 503\n\n\nrecord Plain:\n    n: int\n\n\n";
const MAIN: &str = "\n\ndef main() -> None:\n    print(\"hi\")\n";

fn with(deps: &str) -> Vec<String> {
    errors(&format!("{HEAD}{deps}{MAIN}"))
}

#[test]
fn docstring_is_the_description() {
    let m = parse_ok(&format!(
        "{HEAD}dependency pool() -> Pool:\n    \"\"\"A pool.\"\"\"\n    return Pool(n=1)\n"
    ));
    let d = m.decls.last().unwrap();
    assert_eq!(d.doc.as_ref().unwrap().text, "A pool.");
    assert_eq!(d.body.as_ref().unwrap().stmts.len(), 1);
}

#[test]
fn good_dependencies_check() {
    let src = "\
dependency pool(scope=Scope.App) -> Pool:
    \"\"\"A pool.\"\"\"
    return Pool(n=1)


dependency conn(p: Pool) -> Pool lends raises Busy:
    if p.n > 1:
        raise Busy()
    yield p


dependency plain() -> Plain:
    return Plain(n=1)
";
    assert!(with(src).is_empty(), "{:?}", with(src));
}

#[test]
fn name_is_a_dependency_value() {
    let src = "dependency pool() -> Pool:\n    return Pool(n=1)\n\n\ndef f() -> deps.Dependency:\n    return pool\n";
    let bad = with(src);
    assert!(!bad.iter().any(|m| m.contains("Dependency")), "{bad:?}");
}

#[test]
fn parameters_need_a_type() {
    let bad = with("dependency conn(p) -> Pool:\n    return Pool(n=1)\n");
    assert_eq!(bad, vec!["the parameter `p` has no type"]);
}

#[test]
fn return_type_is_required() {
    let bad = with("dependency pool():\n    return 1\n");
    assert!(
        bad.contains(&"a dependency needs a return type".to_string()),
        "{bad:?}"
    );
}

#[test]
fn scope_is_a_scope_variant() {
    for scope in ["1", "\"app\""] {
        let bad = with(&format!(
            "dependency pool(scope={scope}) -> Pool:\n    return Pool(n=1)\n"
        ));
        assert_eq!(bad, vec!["`scope=` must be `Scope.App` or `Scope.Request`"]);
    }
}

#[test]
fn only_scope_is_a_setting() {
    let bad = with("dependency pool(size=2) -> Pool:\n    return Pool(n=1)\n");
    assert_eq!(bad, vec!["a dependency has no setting named `size`"]);
}

#[test]
fn app_scope_cannot_lend() {
    let bad = with("dependency conn(p: Pool, scope=Scope.App) -> Pool lends:\n    yield p\n");
    assert_eq!(bad, vec!["an app-scoped dependency can't lend"]);
}

#[test]
fn raised_errors_are_json_with_a_status() {
    let bad = with("dependency pool() -> Pool raises Plain:\n    raise Plain(n=1)\n");
    assert_eq!(bad, vec!["the error `Plain` doesn't implement `Json`"]);
    let src = "record NoStatus implements Json:\n    n: int\n\n\ndependency pool() -> Pool raises NoStatus:\n    raise NoStatus(n=1)\n";
    assert_eq!(
        with(src),
        vec!["the error `NoStatus` has no `status` default"]
    );
}

#[test]
fn body_follows_the_function_rules() {
    let bad = with("dependency pool() -> Pool:\n    return 1\n");
    assert_eq!(bad.len(), 1, "{bad:?}");
    let bad = with("dependency conn(p: Pool) -> Pool:\n    yield p\n");
    assert_eq!(
        bad[0],
        "missing `return`: `conn` must return `Pool` on every path"
    );
    assert_eq!(bad[1], "`yield` only works in a function declared `lends`");
}

const WEB: &str = "from deps import dependency, Scope\nfrom json import Json\nfrom web import group, action, Router\n\n\nrecord Pool:\n    n: int\n\n\nrecord Conn:\n    n: int\n\n\nrecord Out implements Json:\n    id: int\n\n\ndependency pool() -> Pool:\n    return Pool(n=1)\n\n\ndependency conn(p: Pool) -> Conn:\n    return Conn(n=p.n)\n\n\ngroup things(path=\"/things\")\n\n\n";

fn web(rest: &str) -> Vec<String> {
    errors(&format!("{WEB}{rest}{MAIN}"))
}

#[test]
fn a_chain_of_dependencies_resolves() {
    let e = web(
        "action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\nAPP = Router(groups=[things], dependencies=[pool, conn])\n",
    );
    assert!(e.is_empty(), "{e:?}");
}

#[test]
fn a_missing_dependency_is_reported_once() {
    let e = web(
        "action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\naction things.other(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\nAPP = Router(groups=[things], dependencies=[conn])\n",
    );
    assert_eq!(e, vec!["nothing provides `Pool`"]);
}

#[test]
fn without_a_router_a_parameter_is_still_missing() {
    let e = web("action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n");
    assert_eq!(e, vec!["nothing provides `Conn`"]);
}

#[test]
fn a_member_list_supplies_what_the_router_lacks() {
    let e = web(
        "action things.make(c: Conn, dependencies=[pool, conn]) -> Out:\n    return Out(id=c.n)\n\n\nAPP = Router(groups=[things])\n",
    );
    assert!(e.is_empty(), "{e:?}");
}

#[test]
fn a_group_list_replaces_the_router_dependency() {
    let src = WEB.replace(
        "group things(path=\"/things\")",
        "dependency other() -> Pool:\n    return Pool(n=2)\n\n\ngroup things(path=\"/things\", dependencies=[other])",
    );
    let e = errors(&format!(
        "{src}action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\nAPP = Router(groups=[things], dependencies=[pool, conn])\n{MAIN}"
    ));
    assert!(e.is_empty(), "{e:?}");
}

#[test]
fn two_providers_in_one_list_are_a_duplicate() {
    let e = web(
        "dependency pool2() -> Pool:\n    return Pool(n=2)\n\n\nAPP = Router(groups=[things], dependencies=[pool, pool2])\n",
    );
    assert_eq!(e, vec!["two dependencies in this list provide `Pool`"]);
}

#[test]
fn a_loop_is_reported_on_the_closing_dependency() {
    let src = WEB
        .replace(
            "dependency pool() -> Pool:",
            "dependency pool(c: Conn) -> Pool:",
        )
        .replace("return Pool(n=1)", "return Pool(n=c.n)")
        .replace("conn(p: Pool)", "conn(q: Pool)")
        .replace("Conn(n=p.n)", "Conn(n=q.n)");
    let e = errors(&format!(
        "{src}action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\nAPP = Router(groups=[things], dependencies=[pool, conn])\n{MAIN}"
    ));
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("needs itself through a loop"), "{e:?}");
}

#[test]
fn an_app_dependency_cannot_need_a_request_one() {
    let src = WEB.replace(
        "dependency conn(p: Pool)",
        "dependency conn(p: Pool, scope=Scope.App)",
    );
    let e = errors(&format!(
        "{src}action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\nAPP = Router(groups=[things], dependencies=[pool, conn])\n{MAIN}"
    ));
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("request-scoped"), "{e:?}");
}

#[test]
fn a_non_literal_router_list_is_an_error() {
    let e = web(
        "action things.make(c: Conn) -> Out:\n    return Out(id=c.n)\n\n\nALL = [pool, conn]\nAPP = Router(groups=[things], dependencies=ALL)\n",
    );
    assert_eq!(e, vec!["`dependencies=` must be a literal list"]);
}
