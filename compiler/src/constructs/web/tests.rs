use crate::pipeline::ast::*;
use crate::pipeline::parser::tests::parse_ok;

#[test]
fn group_without_body() {
    let m = parse_ok("group posts(path=\"/posts\", load=get_post)\n");
    let d = &m.decls[0];
    assert_eq!(d.head, DeclHead::Form);
    let form = d.form.as_ref().unwrap();
    assert_eq!(form.word.name, "group");
    assert_eq!(d.name.name, "posts");
    assert!(d.body.is_none() && d.ret.is_none());
    let params = d.params.as_ref().unwrap();
    assert_eq!(params.len(), 2);
    assert!(params.iter().all(|p| p.ty.is_none() && p.default.is_some()));
}

#[test]
fn action_with_dotted_name_settings_and_errors() {
    let src = "\
action posts.delete(post, session: Session, available=post.author == me) -> None raises Gone | Locked:
    return None
";
    let m = parse_ok(src);
    let d = &m.decls[0];
    let form = d.form.as_ref().unwrap();
    assert_eq!(form.word.name, "action");
    assert_eq!(form.path.parts.len(), 2);
    assert_eq!(d.name.name, "posts.delete");
    let params = d.params.as_ref().unwrap();
    assert!(params[0].ty.is_none() && params[0].default.is_none());
    assert!(params[1].ty.is_some());
    assert_eq!(params[2].name.name, "available");
    assert!(params[2].ty.is_none() && params[2].default.is_some());
    assert_eq!(d.raises.as_ref().unwrap().types.len(), 2);
    assert!(d.body.is_some());
}

#[test]
fn detail_and_listing() {
    let src = "\
detail posts(post) -> PostSchema:
    return post

listing posts.timeline(input: Query) -> list[Item]:
    return []
";
    let m = parse_ok(src);
    assert_eq!(m.decls.len(), 2);
    assert!(m.decls.iter().all(|d| d.head == DeclHead::Form));
    assert_eq!(m.decls[1].name.name, "posts.timeline");
}

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::driver::diag::Diagnostic;
use crate::{check_project, ProjectSpec, SourceMap};

/// The diagnostics of a one-file project.
fn check(src: &str) -> Vec<Diagnostic> {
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
}

fn messages(diags: &[Diagnostic]) -> Vec<&str> {
    diags.iter().map(|d| d.message.as_str()).collect()
}

const MAIN: &str = "\n\ndef main() -> None:\n    print(\"hi\")\n";

#[test]
fn imported_group_and_member_resolve() {
    let src = format!(
        "from legacy_web import group, action\n\n\ndef get(id: int) -> int:\n    return id\n\n\ngroup posts(path=\"/posts\", load=get)\n\naction posts.delete(post) -> None:\n    print(post)\n{MAIN}"
    );
    let diags = check(&src);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn group_binds_a_group_value() {
    let src = format!(
        "from legacy_web import group, Router\n\n\ngroup posts(path=\"/posts\")\n\nrouter = Router(groups=[posts])\n{MAIN}"
    );
    let diags = check(&src);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn unimported_form_word_is_an_error() {
    let src = format!("group posts(path=\"/posts\")\n{MAIN}");
    let diags = check(&src);
    assert_eq!(
        messages(&diags),
        vec!["`group` is a form, but it is not imported"]
    );
}

#[test]
fn unknown_form_word_suggests_the_closest() {
    let src = format!(
        "from legacy_web import detail\n\n\ndetial posts.show(post) -> str:\n    return \"\"\n{MAIN}"
    );
    let diags = check(&src);
    assert_eq!(
        messages(&diags),
        vec!["`detial` is not a form; forms come from `web`"]
    );
    assert_eq!(diags[0].notes, vec!["did you mean `detail`?".to_string()]);
}

#[test]
fn member_of_unknown_group_is_an_error() {
    let src = format!(
        "from legacy_web import action\n\n\naction posts.delete(post) -> None:\n    return None\n{MAIN}"
    );
    let diags = check(&src);
    assert_eq!(
        messages(&diags),
        vec!["`posts` is not a group declared in this module"]
    );
}

#[test]
fn form_word_from_another_module_is_not_a_form() {
    let src = format!("from json import group\n\n\ngroup posts(path=\"/posts\")\n{MAIN}");
    let diags = check(&src);
    assert!(!diags.is_empty());
}

const PRELUDE: &str = "from json import Json\nfrom legacy_web import group, detail, listing, action\n\n\nrecord Out implements Json:\n    id: int\n\n\nrecord Plain:\n    id: int\n\n\ndef get(id: int) -> Out:\n    return Out(id=id)\n\n\ngroup posts(path=\"/posts\", load=get)\n\n";

fn with_prelude(forms: &str) -> Vec<String> {
    let diags = check(&format!("{PRELUDE}{forms}{MAIN}"));
    diags.iter().map(|d| d.message.clone()).collect()
}

#[test]
fn object_takes_the_type_load_returns() {
    let ok = with_prelude("detail posts(post) -> Out:\n    return post\n");
    assert!(ok.is_empty(), "{ok:?}");
    let bad = with_prelude("detail posts(post) -> Out:\n    return post.missing\n");
    assert_eq!(bad.len(), 1, "{bad:?}");
}

#[test]
fn settings_are_typed() {
    let ok = with_prelude(
        "action posts.a(post, available=post.id > 1, disabled=None) -> None:\n    print(post.id)\n",
    );
    assert!(ok.is_empty(), "{ok:?}");
    let bad = with_prelude("action posts.a(post, available=1) -> None:\n    print(post.id)\n");
    assert_eq!(bad.len(), 1, "{bad:?}");
    assert!(bad[0].starts_with("`available=` must be a `bool`"));
}

#[test]
fn outputs_must_be_json() {
    let bad = with_prelude("detail posts(post) -> Plain:\n    return Plain(id=1)\n");
    assert_eq!(bad, vec!["the output `Plain` doesn't implement `Json`"]);
    let bad = with_prelude("listing posts() -> list[Plain]:\n    return []\n");
    assert_eq!(bad, vec!["the list item `Plain` doesn't implement `Json`"]);
}

#[test]
fn members_are_unique() {
    let bad = with_prelude(
        "action posts.a(post) -> None:\n    print(post.id)\n\naction posts.a(post) -> None:\n    print(post.id)\n",
    );
    assert_eq!(bad, vec!["`posts` already has a member named `a`"]);
}

const SESSION_PRELUDE: &str = "import legacy_orm\nfrom legacy_deps import dependency, Scope\nfrom json import Json\nfrom legacy_orm import DatabaseUrl, Session\nfrom legacy_web import Router, group, detail, listing, action\n\n\nrecord Out implements Json:\n    id: int\n\n\ndependency url(scope=Scope.App) -> DatabaseUrl:\n    return DatabaseUrl(\":memory:\")\n\n\ndef get(session: Session, id: int) -> Out:\n    return Out(id=id)\n\n\ngroup posts(path=\"/posts\", load=get)\n\n";

const SESSION_MAIN: &str = "\n\ndef main() -> None:\n    router = Router(groups=[posts], dependencies=[url, legacy_orm.database, legacy_orm.session])\n    print(router.names is None)\n";

#[test]
fn session_is_a_dependency_of_forms_and_load() {
    let src = format!(
        "{SESSION_PRELUDE}detail posts(post, session: Session) -> Out:\n    return post\n\nlisting posts.all(session: Session) -> list[Out]:\n    return []\n{SESSION_MAIN}"
    );
    let diags = check(&src);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn two_session_parameters_share_one_dependency() {
    let src = format!(
        "{SESSION_PRELUDE}action posts.a(post, a: Session, b: Session) -> None:\n    print(post.id)\n{SESSION_MAIN}"
    );
    let diags = check(&src);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn session_without_a_provider_is_missing() {
    let src = format!("{SESSION_PRELUDE}detail posts(post) -> Out:\n    return post\n{MAIN}")
        .replace("print(\"hi\")", "print(posts.path)");
    let diags = check(&src);
    assert_eq!(messages(&diags), vec!["nothing provides `Session`"]);
}
