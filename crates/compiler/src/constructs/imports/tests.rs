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

#[test]
fn imports_of_a_dependency_say_to_qualify_it() {
    let auth = "from deps import dependency\n\n\ndependency user() -> int:\n    return 1\n";
    let main = "from auth import user\n\n\ndef main() -> None:\n    pass\n";
    let diags = check(&[("main.ouro", main), ("auth.ouro", auth)]);
    assert_eq!(
        messages(&diags),
        ["`user` of module `auth` is a `dependency`, which has no name to import"]
    );
}

#[test]
fn imports_of_a_use_that_failed_add_no_error() {
    let lib = "from web import router\n\n\nrouter app(routes=[missing])\n";
    let main = "from lib import app\n\n\ndef main() -> None:\n    pass\n";
    let diags = check(&[("main.ouro", main), ("lib.ouro", lib)]);
    assert!(
        !messages(&diags).iter().any(|m| m.contains("app")),
        "{:?}",
        messages(&diags)
    );
    assert_eq!(diags.len(), 1, "{:?}", messages(&diags));
}
