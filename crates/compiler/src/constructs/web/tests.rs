use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{check_project, ProjectSpec, SourceMap};

fn errors(body: &str) -> Vec<String> {
    let src = format!(
        "from deps import Scope, dependency\nfrom json import Json, Names\nfrom web import ActionGroup, ActionResult, Route, Request, Response, action, detail, router\n\n\nrecord Post implements Json:\n    id: int\n\n\nrecord Gone:\n    status: int = 410\n\n\n{body}"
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
        "{DETAIL}def main() -> None:\n    b: Post = run_get_post(Post(id=1), Request(method=\"GET\", path=\"/\", body=\"\", headers=[]))\n"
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
fn a_detail_takes_only_actions() {
    let src = "detail get_post(limit=3):\n    def run(post: Post) -> Post:\n        return post\n";
    assert_eq!(
        errors(src),
        ["`detail` has no setting `limit`; it takes actions"]
    );
}

const DETAIL_ACTIONS: &str = "post_actions: ActionGroup[Post] = ActionGroup()\n\n\n";

#[test]
fn a_detail_with_actions_checks() {
    let src = format!("{DETAIL_ACTIONS}detail get_post(actions=post_actions):\n    def run(post: Post) -> Post:\n        return post\n");
    assert_eq!(errors(&src), Vec::<String>::new());
}

#[test]
fn a_detail_with_actions_needs_the_object() {
    let src = format!("{DETAIL_ACTIONS}detail get_post(actions=post_actions):\n    def run(request: Request) -> Post:\n        return Post(id=1)\n");
    assert_eq!(
        errors(&src),
        ["`actions=` offers actions on a `Post`: `run` needs a parameter of that type"]
    );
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
fn a_router_prefixes_its_routes_and_a_parent_reports_what_they_still_need() {
    assert_eq!(
        router_errors("router posts(path=\"/posts\", routes=[get_post], dependencies=[me])\n\n\nrouter app(routes=[*posts.routes])"),
        ["nothing provides `post` to `GET /posts/{id}`: add a dependency named `post` to a router"]
    );
}

#[test]
fn a_router_nests_another_routers_routes_and_names_a_dependency_by_module() {
    let auth = "from deps import dependency\nfrom json import Json\nfrom web import Request\n\n\nrecord User implements Json:\n    id: int\n\n\ndependency me(request: Request) -> User:\n    return User(id=1)\n";
    let users = "from auth import User\nfrom web import detail, router\n\n\ndetail get_user:\n    def run(me: User) -> User:\n        return me\n\n\nrouter users(path=\"/users\", routes=[get_user])\n";
    let main = "import auth\nfrom users import users\nfrom web import router\n\n\nrouter app(routes=[*users.routes], dependencies=[auth.me])\n\n\ndef main() -> None:\n    pass\n";
    let (map, a) = project(&[("main", main), ("users", users), ("auth", auth)]);
    let bad: Vec<_> = a.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert!(bad.is_empty(), "{bad:?}");
    let rust = crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map);
    assert!(
        rust.contains("\"/users\"") && rust.contains("\"/{id}\""),
        "{rust}"
    );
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

const PING: &str = "detail ping:\n    def run(me: Gone) -> Post:\n        return Post(id=1)\n\n\n";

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
    let src = "from web import listing\n\n\nrecord Item implements Json:\n    id: int\n\n\nlisting ping(id: int) -> list[Item]:\n    return []\n\n\nrouter app(routes=[ping])";
    assert_eq!(
        router_errors(src),
        ["`id` exists only in a route whose path has `{id}`, but `POST /lists/ping` needs it"]
    );
}

#[test]
fn a_need_must_have_the_type_its_dependency_returns() {
    let src = format!("{PING}router app(routes=[ping], dependencies=[me])");
    assert_eq!(router_errors(&src), ["expected `Gone`, found `Post`"]);
}

#[test]
fn a_mismatched_need_is_reported_at_the_users_parameter() {
    let src = format!(
        "from deps import dependency\nfrom json import Json\nfrom web import Request, detail, router\n\n\nrecord Post implements Json:\n    id: int\n\n\nrecord Gone:\n    status: int = 410\n\n\ndependency me(request: Request) -> Post:\n    return Post(id=1)\n\n\n{PING}router app(routes=[ping], dependencies=[me])\n\n\ndef main() -> None:\n    pass\n"
    );
    let (map, a) = project(&[("main", &src)]);
    let bad: Vec<_> = a.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert_eq!(bad.len(), 1, "{bad:?}");
    let span = bad[0].span;
    assert_eq!(&map.text(span.file)[span.start..span.end], "me: Gone");
}

#[test]
fn a_mounted_router_checks_the_types_of_its_own_names() {
    let src = format!("{PING}router posts(path=\"/p\", routes=[ping], dependencies=[me])");
    assert_eq!(router_errors(&src), ["expected `Gone`, found `Post`"]);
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

#[test]
fn an_action_group_names_its_model_in_its_declared_type() {
    let src = "from web import ActionGroup\n\n\npost_actions: ActionGroup[Post] = ActionGroup()\n\n\ndef main() -> None:\n    a: list[Route] = post_actions.routes\n    n: int = post_actions.routes\n";
    assert_eq!(errors(src), ["expected `int`, found `list[Route]`"]);
}

const ACTIONS: &str = "record NewPost implements Json:\n    title: str\n\n\npost_actions: ActionGroup[Post] = ActionGroup()\n\n\naction delete on post_actions(label=\"Delete\"):\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n\n\naction create on post_actions(label=\"Create\"):\n    def run(input: NewPost) -> ActionResult:\n        return ActionResult()\n\n\n";

fn action_errors(body: &str) -> Vec<String> {
    errors(&format!("{ACTIONS}{body}\n"))
}

#[test]
fn actions_on_a_group_are_post_routes_a_row_action_on_the_id() {
    let src = format!(
        "from json import Json\nfrom web import ActionGroup, ActionResult, action\n\n\nrecord Post implements Json:\n    id: int\n\n\n{ACTIONS}def main() -> None:\n    pass\n"
    );
    let rust = crate::constructs::lending::tests::generated(&src);
    assert!(rust.contains("\"/{id}/delete\""), "{rust}");
    assert!(rust.contains("\"/create\""), "{rust}");
}

#[test]
fn an_action_needs_a_label() {
    assert_eq!(
        action_errors("action hide on post_actions:\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n"),
        ["`action` needs a `label=`, as in `action delete on post_actions(label=\"Delete\"):`"]
    );
}

#[test]
fn an_action_needs_run() {
    assert_eq!(
        action_errors("action hide on post_actions(label=\"Hide\"):\n    pass\n"),
        ["`action` needs a `def run(...)`"]
    );
}

#[test]
fn an_action_has_only_the_known_hooks() {
    let src = "action hide on post_actions(label=\"Hide\"):\n    def check(post: Post) -> bool:\n        return True\n\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n";
    assert_eq!(
        action_errors(src),
        ["`action` has no hook `check`; it takes available, disabled, run"]
    );
}

#[test]
fn an_action_hook_returning_the_wrong_type_is_reported_at_its_return_type() {
    let src = "from deps import Scope, dependency\nfrom json import Json, Names\nfrom web import ActionGroup, ActionResult, Route, Request, Response, action, detail, router\n\n\nrecord Post implements Json:\n    id: int\n\n\npost_actions: ActionGroup[Post] = ActionGroup()\n\n\naction hide on post_actions(label=\"Hide\"):\n    def available(post: Post) -> int:\n        return 1\n\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n\n\ndef main() -> None:\n    pass\n".to_string();
    let (map, a) = project(&[("main", &src)]);
    let bad: Vec<_> = a.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert_eq!(bad.len(), 1, "{bad:?}");
    assert_eq!(bad[0].message, "expected `bool`, found `int`");
    let span = bad[0].span;
    assert_eq!(&map.text(span.file)[span.start..span.end], "int");
    assert_eq!(
        bad[0].primary_label.as_deref(),
        Some("`available` must return `bool`")
    );
}

#[test]
fn an_action_has_only_the_known_settings() {
    let src = "action hide on post_actions(label=\"Hide\", color=\"red\"):\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n";
    assert_eq!(
        action_errors(src),
        ["`action` has no setting `color`; it takes label, icon, confirm, priority, tool"]
    );
}

#[test]
fn an_action_goes_on_an_action_group() {
    let src = "plain: int = 3\n\n\naction hide on plain(label=\"Hide\"):\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n";
    assert_eq!(
        errors(src),
        ["`plain` isn't an `ActionGroup`: declare it as `plain: ActionGroup[Post] = ActionGroup()`"]
    );
}

#[test]
fn a_router_takes_the_routes_from_an_action_group_and_rejects_a_duplicate() {
    assert_eq!(
        action_errors(
            "router posts(path=\"/posts\", routes=[*post_actions.routes, *post_actions.routes])"
        ),
        ["`POST /posts/{id}/delete` is already routed by `post_actions.delete`"]
    );
}

#[test]
fn the_app_router_checks_what_an_action_needs() {
    assert_eq!(
        action_errors("router app(routes=[*post_actions.routes])"),
        ["nothing provides `post` to `POST /{id}/delete`: add a dependency named `post` to a router"]
    );
}

fn listing_errors(body: &str) -> Vec<String> {
    errors(&format!(
        "from orm import Session, model\nfrom web import listing\n\n\nmodel Author(table=\"authors\"):\n    id: AuthorId\n    handle: str\n\n\nmodel Note(table=\"notes\"):\n    id: NoteId\n    author: Author\n    text: str\n\n\nrecord Item implements Json:\n    id: int\n\n\ndef item(p: Note) -> Item:\n    return Item(id=p.id.value)\n\n\n{body}"
    ))
}

#[test]
fn a_listing_over_a_query_is_a_post_route_under_lists() {
    let src = "listing notes(session: Session, sort=[Note.id.desc], search=[Note.text], filters=[Note.author_id]) -> list[Item]:\n    return session.query(Note).map(item)\n\n\ndef main() -> None:\n    n: int = notes.path\n";
    assert_eq!(listing_errors(src), ["expected `int`, found `str`"]);
}

#[test]
fn a_listing_over_a_list_is_a_route_too() {
    let src = "listing words() -> list[Item]:\n    return [Item(id=1)]\n\n\ndef main() -> None:\n    n: int = words.path\n";
    assert_eq!(listing_errors(src), ["expected `int`, found `str`"]);
}

#[test]
fn a_listing_may_return_an_empty_list_literal() {
    let src = "listing words() -> list[Item]:\n    return []\n\n\ndef main() -> None:\n    pass\n";
    assert_eq!(listing_errors(src), Vec::<String>::new());
}

#[test]
fn a_listing_needs_a_return_type() {
    assert_eq!(
        listing_errors("listing words():\n    return [Item(id=1)]\n"),
        ["`listing` needs a return type: `-> list[PostItem]`"]
    );
}

#[test]
fn a_listing_message_shows_a_union_return_type() {
    assert_eq!(
        listing_errors("listing words() -> Item | None:\n    return None\n"),
        ["a listing returns `list[T]`, not `Item | None`: write `-> list[PostItem]`"]
    );
}

#[test]
fn a_listing_returns_a_list() {
    assert_eq!(
        listing_errors("listing words() -> Item:\n    return Item(id=1)\n"),
        ["a listing returns `list[T]`, not `Item`: write `-> list[PostItem]`"]
    );
}

#[test]
fn a_listing_column_is_a_column_of_the_model() {
    assert_eq!(
        listing_errors("listing notes(session: Session, sort=[Note.nope]) -> list[Item]:\n    return session.query(Note).map(item)\n"),
        ["`Note` has no column `nope`"]
    );
}

#[test]
fn a_listing_column_is_not_a_relationship() {
    assert_eq!(
        listing_errors("listing notes(session: Session, filters=[Note.author]) -> list[Item]:\n    return session.query(Note).map(item)\n"),
        ["`Note.author` is a relationship, not a column; use `Note.author_id`"]
    );
}

#[test]
fn a_listing_may_name_a_related_rows_column() {
    let src = "listing notes(session: Session, sort=[Note.author.handle.desc], search=[Note.author.handle], filters=[Note.author.id]) -> list[Item]:\n    return session.query(Note).map(item)\n\n\ndef main() -> None:\n    pass\n";
    let rust = crate::constructs::lending::tests::generated(&format!(
        "from json import Json\nfrom orm import Session, model\nfrom web import listing\n\n\nmodel Author(table=\"authors\"):\n    id: AuthorId\n    handle: str\n\n\nmodel Note(table=\"notes\"):\n    id: NoteId\n    author: Author\n\n\nrecord Item implements Json:\n    id: int\n\n\ndef item(p: Note) -> Item:\n    return Item(id=p.id.value)\n\n\n{src}"
    ));
    assert!(rust.contains("\"author.handle\""), "{rust}");
}

#[test]
fn a_listing_reports_a_path_that_names_no_column() {
    assert_eq!(
        listing_errors("listing notes(session: Session, search=[Note.author.nope]) -> list[Item]:\n    return session.query(Note).map(item)\n"),
        ["`Author` has no column `nope`"]
    );
}

#[test]
fn a_listing_searches_only_str_columns() {
    let src = "from json import Json\nfrom orm import Session, model\nfrom web import listing\n\n\nmodel Author(table=\"authors\"):\n    id: AuthorId\n\n\nmodel Note(table=\"notes\"):\n    id: NoteId\n    author: Author\n\n\nrecord Item implements Json:\n    id: int\n\n\nlisting notes(session: Session, search=[Note.author.id]) -> list[Item]:\n    return []\n\n\ndef main() -> None:\n    pass\n";
    let (map, a) = project(&[("main", src)]);
    let bad: Vec<_> = a.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert_eq!(bad.len(), 1, "{bad:?}");
    let span = bad[0].span;
    assert_eq!(&map.text(span.file)[span.start..span.end], "Note.author.id");
}

#[test]
fn only_a_sort_has_a_direction() {
    assert_eq!(
        listing_errors("listing notes(session: Session, search=[Note.text.desc]) -> list[Item]:\n    return session.query(Note).map(item)\n"),
        ["`search=` takes plain columns: drop `.desc`"]
    );
}

const NOTE_ACTIONS: &str = "note_actions: ActionGroup[Note] = ActionGroup()\n\n\n";

#[test]
fn a_listing_with_actions_checks() {
    let src = format!("{NOTE_ACTIONS}listing notes(session: Session, actions=note_actions) -> list[Item]:\n    return session.query(Note).map(item)\n");
    assert_eq!(listing_errors(&src), Vec::<String>::new());
}

#[test]
fn a_listings_actions_name_an_action_group() {
    assert_eq!(
        listing_errors("listing words(actions=[]) -> list[Item]:\n    return [Item(id=1)]\n"),
        ["`actions=` names an `ActionGroup`, as in `actions=post_actions`"]
    );
}

#[test]
fn a_listings_actions_are_those_of_the_columns_model() {
    let src = "author_actions: ActionGroup[Author] = ActionGroup()\n\n\nlisting notes(session: Session, sort=[Note.id.desc], actions=author_actions) -> list[Item]:\n    return session.query(Note).map(item)\n";
    assert_eq!(
        listing_errors(src),
        ["`actions=` offers actions on `Author` rows, but this listing's columns are `Note`'s"]
    );
}

#[test]
fn a_listing_with_actions_lists_rows_of_a_query() {
    let src = format!("{NOTE_ACTIONS}listing words(actions=note_actions) -> list[Item]:\n    return [Item(id=1)]\n");
    assert_eq!(
        listing_errors(&src),
        ["`list[Item]` can't be used for `S`, which must implement `ActedSource[Item, Note]`"]
    );
}

#[test]
fn a_listing_column_of_another_model_than_the_query_is_rejected() {
    assert_eq!(
        listing_errors("listing notes(session: Session, sort=[Author.handle]) -> list[Item]:\n    return session.query(Note).map(item)\n"),
        ["`MappedQuery[Note, Item]` can't be used for `S`, which must implement `Listable[Item, Author]`"]
    );
}

#[test]
fn a_listing_over_a_list_takes_no_columns() {
    assert_eq!(
        listing_errors("listing words(sort=[Note.text]) -> list[Item]:\n    return [Item(id=1)]\n"),
        ["`list[Item]` can't be used for `S`, which must implement `Listable[Item, Note]`"]
    );
}

#[test]
fn a_listing_route_answers_post_on_lists() {
    let src = "from json import Json\nfrom orm import Session, model\nfrom web import listing\n\n\nmodel Note(table=\"notes\"):\n    id: NoteId\n    text: str\n\n\nrecord Item implements Json:\n    id: int\n\n\ndef item(n: Note) -> Item:\n    return Item(id=n.id.value)\n\n\nlisting notes(session: Session, search=[Note.text]) -> list[Item]:\n    return session.query(Note).map(item)\n\n\ndef main() -> None:\n    pass\n";
    let rust = crate::constructs::lending::tests::generated(src);
    assert!(rust.contains("\"POST\""), "{rust}");
    assert!(rust.contains("\"/lists/notes\""), "{rust}");
}

#[test]
fn an_action_can_be_disabled_with_a_reason() {
    let hooks = "action hide on post_actions(label=\"Hide\"):\n    def disabled(post: Post) -> str | None:\n        return None\n\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n";
    assert_eq!(action_errors(hooks), Vec::<String>::new());
}

#[test]
fn an_action_that_doesnt_take_the_object_isnt_offered_on_rows() {
    let src = format!(
        "from json import Json\nfrom web import ActionGroup, ActionResult, action\n\n\nrecord Post implements Json:\n    id: int\n\n\n{ACTIONS}def main() -> None:\n    pass\n"
    );
    let rust = crate::constructs::lending::tests::generated(&src);
    let offered: Vec<bool> = rust
        .match_indices("v_on_row: ")
        .filter_map(|(i, key)| rust[i + key.len()..].split([',', ' ']).next()?.parse().ok())
        .collect();
    assert_eq!(offered, [true, false], "{rust}");
}

#[test]
fn a_mounted_routes_input_is_read_in_the_module_that_wrote_it() {
    let shapes = "from json import Json\n\n\nrecord Wanted implements Json:\n    n: int\n";
    let lib = "from shapes import Wanted\nfrom web import ActionGroup, ActionResult, action, listing, router\n\n\ngroup: ActionGroup[int] = ActionGroup()\n\n\naction add on group(label=\"Add\"):\n    def run(input: Wanted) -> ActionResult:\n        return ActionResult()\n\n\nlisting items(input: Wanted) -> list[int]:\n    return [input.n]\n\n\nrouter lib(path=\"/lib\", routes=[items, *group.routes])\n";
    let main = "from lib import lib\nfrom web import router\n\n\nrouter app(routes=[*lib.routes])\n\n\ndef main() -> None:\n    pass\n";
    let (_, a) = project(&[("main", main), ("lib", lib), ("shapes", shapes)]);
    let bad: Vec<_> = a
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| &d.message)
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn an_actions_hooks_name_one_object() {
    let src = "action block on post_actions(label=\"Block\"):\n    def available(other: Post) -> bool:\n        return True\n\n    def run(post: Post) -> ActionResult:\n        return ActionResult()\n";
    assert_eq!(
        action_errors(src),
        ["`post` is a second `Post` beside `other`, so which one the actions are on is unclear: give one a type of its own, as in `record Viewer:`"]
    );
}

#[test]
fn a_detail_with_actions_has_one_object() {
    let src = format!("{DETAIL_ACTIONS}detail get_post(actions=post_actions):\n    def run(post: Post, other: Post) -> Post:\n        return post\n");
    assert_eq!(
        errors(&src),
        ["`other` is a second `Post` beside `post`, so which one the actions are on is unclear: give one a type of its own, as in `record Viewer:`"]
    );
}
