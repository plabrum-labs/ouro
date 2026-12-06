use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::driver::diag::Diagnostic;
use crate::driver::source::library;
use crate::{check_project, ProjectSpec, SourceMap};

/// Check a project of in-memory files (`main.ouro` is the entry); the
/// diagnostics of every file.
fn check(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let texts: HashMap<PathBuf, String> = files
        .iter()
        .map(|(n, t)| (PathBuf::from(format!("/proj/{n}")), (*t).to_string()))
        .collect();
    let main = PathBuf::from("/proj/main.ouro");
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| -> Result<String, String> {
        texts.get(p).cloned().ok_or_else(|| "missing".to_string())
    };
    let mut map = SourceMap::new();
    check_project(&mut map, &spec, &read)
}

fn messages(diags: &[Diagnostic]) -> Vec<&str> {
    diags.iter().map(|d| d.message.as_str()).collect()
}

#[test]
fn imports_library_module_resolves() {
    let main =
        "from ouro_testlib import greet\n\n\ndef main() -> None:\n    print(greet(\"a\").text)\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_project_file_shadows_library() {
    let shadow = "def greet(n: int) -> int:\n    return n + 1\n";
    let main = "from ouro_testlib import greet\n\n\ndef main() -> None:\n    print(greet(1))\n";
    let diags = check(&[("main.ouro", main), ("ouro_testlib.ouro", shadow)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_every_library_module_checks_clean() {
    for n in library::names() {
        let main = format!("import {n}\n\n\ndef main() -> None:\n    pass\n");
        let diags = check(&[("main.ouro", &main)]);
        assert!(diags.is_empty(), "{n}: {:?}", messages(&diags));
    }
}

#[test]
fn imports_ouro_regex_rejected_from_user_file() {
    let main = "from ouro_regex import full_match\n\n\ndef main() -> None:\n    print(full_match(\"a\", \"a\"))\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(
        messages(&diags).contains(&"no module named `ouro_regex`"),
        "{:?}",
        messages(&diags)
    );
}

#[test]
fn imports_library_module_can_use_ouro_regex() {
    let main = "from ouro_testlib_regex import matches\n\n\ndef main() -> None:\n    print(matches(\"a\", \"a\"))\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_project_file_named_ouro_regex_does_not_hijack_library() {
    let fake = "def full_match(s: int, pattern: int) -> int:\n    return s\n";
    let main = "from ouro_testlib_regex import matches\n\n\ndef main() -> None:\n    print(matches(\"a\", \"a\"))\n";
    let diags = check(&[("main.ouro", main), ("ouro_regex.ouro", fake)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_checked_from_library_checks_resolves() {
    let main = "from checks import Checked\n\n\ndef main() -> None:\n    print(1)\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_checked_from_project_checks_is_missing() {
    let own = "def length(n: int) -> int:\n    return n\n";
    let main = "from checks import Checked\n\n\ndef main() -> None:\n    print(1)\n";
    let diags = check(&[("main.ouro", main), ("checks.ouro", own)]);
    assert!(
        messages(&diags)
            .iter()
            .any(|m| m.contains("has no name `Checked`")),
        "{:?}",
        messages(&diags)
    );
}

#[test]
fn imports_json_from_library_json_resolves() {
    let main = "from json import Json\n\n\ndef main() -> None:\n    print(1)\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_json_unknown_name_is_missing() {
    let main = "from json import Nope\n\n\ndef main() -> None:\n    print(1)\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(
        messages(&diags)
            .iter()
            .any(|m| m.contains("has no name `Nope`")),
        "{:?}",
        messages(&diags)
    );
}

#[test]
fn imports_json_validation_error_importable() {
    let main = "from json import ValidationError\n\n\ndef f() -> None raises ValidationError:\n    raise ValidationError(problems=[])\n\n\ndef main() -> None:\n    try:\n        f()\n    except ValidationError as e:\n        print(e.status)\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}

#[test]
fn imports_json_names_importable() {
    let main = "from json import Names\n\n\ndef pick(n: Names) -> Names:\n    return n\n\n\ndef main() -> None:\n    a: Names = pick(Names.Camel)\n    _ = pick(Names.AsWritten)\n    _ = a\n";
    let diags = check(&[("main.ouro", main)]);
    assert!(diags.is_empty(), "{:?}", messages(&diags));
}
