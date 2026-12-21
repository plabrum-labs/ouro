use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{check_project, ProjectSpec, SourceMap};

fn errors(body: &str) -> Vec<String> {
    let src = format!(
        "from deps import Scope, dependency\nfrom json import Json, Names\nfrom web import Route, Request, Response, detail, router\n\n\nrecord Post implements Json:\n    id: int\n\n\nrecord Gone:\n    status: int = 410\n\n\n{body}"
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

const DETAIL: &str = "detail get_post:\n    def run(post: Post, request: Request) -> Post raises Gone:\n        if post.id == 0:\n            raise Gone()\n        return post\n\n\n";

#[test]
fn a_detail_is_a_get_route_on_the_id() {
    let src = format!(
        "{DETAIL}def main() -> None:\n    r: Route = get_post\n    n: int = get_post.path\n"
    );
    assert_eq!(errors(&src), ["expected `int`, found `str`"]);
}

#[test]
fn a_detail_keeps_the_hook_and_lists_its_parameters_as_needs() {
    let src = format!(
        "{DETAIL}def main() -> None:\n    a: None = needs_of_get_post(Post(id=1), Request(method=\"GET\", path=\"/\", body=\"\", headers=[]))\n    b: Post = run_get_post(Post(id=1), Request(method=\"GET\", path=\"/\", body=\"\", headers=[]))\n"
    );
    assert_eq!(
        errors(&src),
        ["`run_get_post` can raise `Gone`, which `main` can't pass on"]
    );
}

#[test]
fn a_detail_doesnt_take_on() {
    let src =
        "detail get_post on actions:\n    def run(post: Post) -> Post:\n        return post\n";
    assert_eq!(
        errors(src),
        ["`detail` doesn't take `on`: write the loader as a dependency named like the parameter of `run`"]
    );
}

#[test]
fn a_detail_needs_run() {
    assert_eq!(
        errors("detail get_post:\n    pass\n"),
        ["`detail` needs a `def run(...)`"]
    );
}

#[test]
fn run_needs_a_return_type() {
    let src = "detail get_post:\n    def run(post: Post):\n        pass\n";
    assert_eq!(
        errors(src),
        [
            "`run` needs a return type",
            "this function needs a return type after its parameters, as in `-> None`"
        ]
    );
}

#[test]
fn a_detail_has_no_settings_yet() {
    let src = "detail get_post(limit=3):\n    def run(post: Post) -> Post:\n        return post\n";
    assert_eq!(errors(src), ["`detail` has no settings yet"]);
}

#[test]
fn a_detail_route_answers_get_on_the_id() {
    let src = "from json import Json\nfrom web import Route, Request, detail\n\n\nrecord Post implements Json:\n    id: int\n\n\ndetail get_post:\n    def run(post: Post) -> Post:\n        return post\n\n\ndef main() -> None:\n    pass\n";
    let rust = crate::constructs::lending::tests::generated(src);
    assert!(rust.contains("\"GET\""), "{rust}");
    assert!(rust.contains("\"/{id}\""), "{rust}");
}

const ROUTER_PRELUDE: &str = "dependency me(request: Request) -> Post:\n    return Post(id=1)\n\n\ndependency signed_in(me: Post) -> None:\n    return None\n\n\ndependency pool(scope=Scope.App) -> Post:\n    return Post(id=1)\n\n\ndetail get_post:\n    def run(post: Post) -> Post:\n        return post\n\n\n";

fn router_errors(body: &str) -> Vec<String> {
    errors(&format!("{ROUTER_PRELUDE}{body}\n"))
}

fn project(files: &[(&str, &str)]) -> (crate::SourceMap, crate::ProjectAnalysis) {
    let main = PathBuf::from("/proj/main.ouro");
    let texts: HashMap<PathBuf, String> = files
        .iter()
        .map(|(n, t)| (PathBuf::from(format!("/proj/{n}.ouro")), t.to_string()))
        .collect();
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| texts.get(p).cloned().ok_or_else(|| "missing".to_string());
    let mut map = SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    (map, a)
}

#[test]
fn a_router_prefixes_its_routes_and_lists_what_they_still_need() {
    let src = format!(
        "from deps import dependency\nfrom json import Json\nfrom web import Request, detail, router\n\n\nrecord Post implements Json:\n    id: int\n\n\n{ROUTER_PRELUDE}router posts(path=\"/posts\", routes=[get_post], dependencies=[me], guards=[signed_in])\n\n\ndef main() -> None:\n    pass\n"
    );
    let rust = crate::constructs::lending::tests::generated(&src);
    assert!(rust.contains("\"GET /posts/{id}\""), "{rust}");
    assert!(rust.contains("\"request: Request; post: Post\""), "{rust}");
}

#[test]
fn a_router_nests_another_routers_routes_and_names_a_dependency_by_module() {
    let auth = "from deps import dependency\nfrom json import Json\nfrom web import Request\n\n\nrecord User implements Json:\n    id: int\n\n\ndependency me(request: Request) -> User:\n    return User(id=1)\n";
    let users = "from json import Json\nfrom web import detail, router\n\n\nrecord User implements Json:\n    id: int\n\n\ndetail get_user:\n    def run(me: User) -> User:\n        return me\n\n\nrouter users(path=\"/users\", routes=[get_user])\n";
    let main = "import auth\nfrom users import users\nfrom web import router\n\n\nrouter app(routes=[*users.routes], dependencies=[auth.me])\n\n\ndef main() -> None:\n    pass\n";
    let (map, a) = project(&[("main", main), ("users", users), ("auth", auth)]);
    let bad: Vec<_> = a.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert!(bad.is_empty(), "{bad:?}");
    let rust = crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map);
    assert!(rust.contains("\"GET /users/{id}\""), "{rust}");
}

#[test]
fn a_duplicate_method_and_path_is_an_error_at_the_second() {
    let src = "router posts(path=\"/posts\", routes=[get_post, get_post])";
    assert_eq!(
        router_errors(src),
        ["`GET /posts/{id}` is already routed by `get_post`"]
    );
}

#[test]
fn a_mounted_router_takes_no_app_scoped_dependency() {
    let src = "router posts(path=\"/posts\", routes=[get_post], dependencies=[pool])";
    assert_eq!(
        router_errors(src),
        ["app-scoped dependencies go on the app router, the `router` without `path`"]
    );
}

#[test]
fn a_guard_cant_be_app_scoped() {
    let src = "router app(routes=[get_post], guards=[pool])";
    assert_eq!(
        router_errors(src),
        ["a guard runs on every request, so it can't be app-scoped"]
    );
}

#[test]
fn a_mounted_router_takes_no_names() {
    let src = "router posts(path=\"/posts\", routes=[get_post], names=Names.Camel)";
    assert_eq!(
        router_errors(src),
        ["only the app router's `names=` applies"]
    );
}

#[test]
fn a_dependency_item_must_be_a_dependency() {
    let src = "router posts(path=\"/posts\", routes=[get_post], dependencies=[get_post])";
    assert_eq!(
        router_errors(src),
        ["`get_post` isn't a dependency: declare it with `dependency get_post(...) -> T:`"]
    );
}

#[test]
fn a_route_item_must_be_a_route() {
    let src = "router posts(path=\"/posts\", routes=[3])";
    assert_eq!(
        router_errors(src),
        ["a route is the name of a `detail`, `listing` or `action`, or `*router.routes`"]
    );
}

const PING: &str = "def needs_of_ping(me: Gone) -> None: ...\n\n\nping = Route(method=\"GET\", path=\"/ping\", needs=[], handle=fn(d, r) => Response(status=200, body=\"\"))\n\n\n";

#[test]
fn the_app_needs_a_provider_for_a_nested_routes_names() {
    let src =
        "router posts(path=\"/posts\", routes=[get_post])\n\n\nrouter app(routes=[*posts.routes])";
    assert_eq!(
        router_errors(src),
        ["nothing provides `post` to `GET /posts/{id}`: add a dependency named `post` to a router"]
    );
}

#[test]
fn the_app_needs_a_provider_for_its_own_routes_names() {
    assert_eq!(
        router_errors("router app(routes=[get_post])"),
        ["nothing provides `post` to `GET /{id}`: add a dependency named `post` to a router"]
    );
}

#[test]
fn id_exists_only_in_a_route_with_an_id_segment() {
    let src = "def needs_of_ping(id: int) -> None: ...\n\n\nping = Route(method=\"GET\", path=\"/ping\", needs=[], handle=fn(d, r) => Response(status=200, body=\"\"))\n\n\nrouter app(routes=[ping])";
    assert_eq!(
        router_errors(src),
        ["`id` exists only in a route whose path has `{id}`, but `GET /ping` needs it"]
    );
}

#[test]
fn a_need_must_have_the_type_its_dependency_returns() {
    let src = format!("{PING}router app(routes=[ping], dependencies=[me])");
    assert_eq!(
        router_errors(&src),
        ["`me` is a `Gone` in `GET /ping`, but the dependency `me` returns `Post`"]
    );
}

#[test]
fn a_mounted_router_checks_the_types_of_its_own_names() {
    let src = format!("{PING}router posts(path=\"/p\", routes=[ping], dependencies=[me])");
    assert_eq!(
        router_errors(&src),
        ["`me` is a `Gone` in `GET /p/ping`, but the dependency `me` returns `Post`"]
    );
}

#[test]
fn dependencies_cant_need_each_other_in_a_cycle() {
    let src = "dependency a(b: Post) -> Post:\n    return b\n\n\ndependency b(a: Post) -> Post:\n    return a\n\n\nrouter app(routes=[get_post], dependencies=[a, b])";
    assert_eq!(router_errors(src), ["`a` needs itself through `b`"]);
}

#[test]
fn an_app_scoped_dependency_cant_need_a_request_scoped_one() {
    let src = "dependency config(me: Post, scope=Scope.App) -> Post:\n    return me\n\n\nrouter app(routes=[get_post], dependencies=[me, config])";
    assert_eq!(
        router_errors(src),
        ["the app-scoped `config` can't need the request-scoped `me`"]
    );
}

#[test]
fn an_app_scoped_dependency_cant_need_the_request() {
    let src = "dependency config(request: Request, scope=Scope.App) -> Post:\n    return Post(id=1)\n\n\nrouter app(routes=[get_post], dependencies=[config])";
    assert_eq!(
        router_errors(src),
        ["the app-scoped `config` can't need `request`, which exists only while a request is handled"]
    );
}

#[test]
fn an_app_scoped_dependency_needs_something_provided() {
    let src = "dependency config(x: Post, scope=Scope.App) -> Post:\n    return x\n\n\nrouter app(routes=[get_post], dependencies=[me, config])";
    assert_eq!(
        router_errors(src),
        ["nothing provides `x` to the app-scoped `config`: add a dependency named `x` to a router"]
    );
}
