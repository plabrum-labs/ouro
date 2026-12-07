use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{analyze_project, check_project, ProjectSpec, SourceMap};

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

const HEAD: &str = "from json import Json\nfrom legacy_web import Request, Router, group, action\n\n\nrecord Denied implements Json:\n    status: int = 401\n\n\nrecord Out implements Json:\n    ok: bool\n\n\ngroup things(path=\"/things\")\n\n\n";

fn with(rest: &str) -> Vec<String> {
    errors(&format!("{HEAD}{rest}"))
}

#[test]
fn good_guards_check_at_every_layer() {
    let src = "\
def one(r: Request) -> None raises Denied:
    raise Denied()


def two(r: Request) -> None:
    return None


action things.make(guards=[two]) -> Out:
    return Out(ok=True)


APP = Router(groups=[things], guards=[one, two])
";
    assert!(with(src).is_empty(), "{:?}", with(src));
}

#[test]
fn a_guard_returns_none() {
    let bad = with("def g(r: Request) -> int:\n    return 1\n\n\naction things.make(guards=[g]) -> Out:\n    return Out(ok=True)\n");
    assert_eq!(bad, vec!["the guard `g` must return `None`"]);
}

#[test]
fn a_list_must_be_literal() {
    let bad = with("def g() -> None:\n    return None\n\n\nL = [g]\n\n\naction things.make(guards=L) -> Out:\n    return Out(ok=True)\n");
    assert_eq!(bad, vec!["`guards=` must be a literal list"]);
}

#[test]
fn only_defs_are_guards() {
    let bad = with("N = 1\n\n\naction things.make(guards=[N]) -> Out:\n    return Out(ok=True)\n");
    assert_eq!(bad, vec!["this isn't a function"]);
}

/// The guard chain of each member (in order), as names, for a one-file project.
fn chains(src: &str) -> Vec<Vec<String>> {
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
    let mut map = SourceMap::new();
    let a = analyze_project(&mut map, &spec, &read);
    let mut keys: Vec<_> = a.typed.deps.guards.iter().collect();
    keys.sort_by_key(|(k, _)| (k.0, k.1 .0));
    keys.into_iter()
        .map(|(_, chain)| {
            chain
                .iter()
                .map(|&f| {
                    a.typed
                        .res
                        .func_decl(&a.program.module, f)
                        .name
                        .name
                        .clone()
                })
                .collect()
        })
        .collect()
}

const GUARDS: &str = "\
def a() -> None:
    return None


def b() -> None:
    return None


def c() -> None:
    return None
";

#[test]
fn the_chain_is_router_then_group_then_member() {
    let src = format!(
        "{HEAD}{GUARDS}\n\ngroup pets(path=\"/pets\", guards=[b])\n\n\naction pets.make(guards=[c]) -> Out:\n    return Out(ok=True)\n\n\nAPP = Router(groups=[pets], guards=[a])\n"
    );
    assert_eq!(chains(&src), vec![vec!["a", "b", "c"]]);
}

#[test]
fn a_repeated_guard_stays_at_its_outermost_place() {
    let src = format!(
        "{HEAD}{GUARDS}\n\ngroup pets(path=\"/pets\", guards=[b, a])\n\n\naction pets.make(guards=[c, a, b]) -> Out:\n    return Out(ok=True)\n\n\nAPP = Router(groups=[pets], guards=[a])\n"
    );
    assert_eq!(chains(&src), vec![vec!["a", "b", "c"]]);
}

#[test]
fn a_guard_with_a_missing_dependency_is_named() {
    let bad = with("record Conn:\n    n: int\n\n\ndef g(c: Conn) -> None:\n    return None\n\n\naction things.make(guards=[g]) -> Out:\n    return Out(ok=True)\n\n\nAPP = Router(groups=[things])\n");
    assert_eq!(bad, vec!["nothing provides `Conn`"]);
}

/// The error lists of a one-file project, as `"401 Denied"` strings, one list
/// per planned member, sorted by member name for a stable order.
fn error_lists(src: &str) -> Vec<Vec<String>> {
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
    let a = analyze_project(&mut SourceMap::new(), &spec, &read);
    let mut lists: Vec<(usize, u32, Vec<String>)> = a
        .typed
        .deps
        .errors
        .iter()
        .map(|((site, m), list)| {
            (
                *site,
                m.0,
                list.iter()
                    .map(|e| format!("{} {}", e.status, e.name))
                    .collect(),
            )
        })
        .collect();
    lists.sort();
    lists.into_iter().map(|(_, _, l)| l).collect()
}

const ERRORS_HEAD: &str = "from json import Json\nfrom legacy_web import Request, Router, group, action\n\n\nrecord Denied implements Json:\n    status: int = 401\n\n\nrecord Banned implements Json:\n    status: int = 403\n\n\nrecord Conflict implements Json:\n    status: int = 409\n\n\nrecord Out implements Json:\n    ok: bool\n\n\ngroup things(path=\"/things\")\n\n\n";

#[test]
fn the_list_has_guards_handler_and_settings_sorted() {
    let src = format!(
        "{ERRORS_HEAD}def one(r: Request) -> None raises Denied:\n    raise Denied()\n\n\ndef two(r: Request) -> None raises Banned:\n    raise Banned()\n\n\naction things.make(guards=[two], available=True, disabled=None) -> None | Conflict raises Denied:\n    return None\n\n\nAPP = Router(groups=[things], guards=[one])\n"
    );
    let lists = error_lists(&src);
    assert_eq!(
        lists,
        vec![vec![
            "401 Denied".to_string(),
            "403 ActionUnavailable".to_string(),
            "403 Banned".to_string(),
            "409 ActionDisabled".to_string(),
            "409 Conflict".to_string(),
        ]]
    );
}

#[test]
fn a_member_with_nothing_to_raise_has_an_empty_list() {
    let src = format!(
        "{ERRORS_HEAD}action things.make(r: Request) -> Out:\n    return Out(ok=True)\n\n\nAPP = Router(groups=[things])\n"
    );
    assert_eq!(error_lists(&src), vec![Vec::<String>::new()]);
}

#[test]
fn decoded_input_adds_validation_error() {
    let src = format!(
        "{ERRORS_HEAD}record In implements Json:\n    n: int\n\n\naction things.make(body: In) -> Out:\n    return Out(ok=True)\n\n\nAPP = Router(groups=[things])\n"
    );
    assert_eq!(
        error_lists(&src),
        vec![vec!["422 ValidationError".to_string()]]
    );
}
