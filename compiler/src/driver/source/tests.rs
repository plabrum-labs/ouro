use std::path::Path;

use super::library;
use crate::driver::span::FileId;
use crate::ImportKind;

#[test]
fn library_finds_ouro_testlib() {
    let src = library::source("ouro_testlib").expect("ouro_testlib is embedded");
    assert!(src.contains("def greet"));
    assert!(library::source("no_such_module").is_none());
    assert!(library::names().contains(&"ouro_testlib"));
}

#[test]
fn library_has_orm() {
    let src = library::source("legacy_orm").expect("orm is embedded");
    assert!(src.contains("def transaction"));
    assert!(src.contains("record Database"));
    assert!(library::names().contains(&"legacy_orm"));
}

#[test]
fn library_path_and_name_round_trip() {
    for n in library::names() {
        assert_eq!(library::name_of(&library::path(n)), Some(n));
    }
}

#[test]
fn library_name_of_ordinary_path_is_none() {
    assert_eq!(library::name_of(Path::new("src/ledger.ouro")), None);
    assert_eq!(library::name_of(Path::new("<ouro>/missing.ouro")), None);
    assert_eq!(library::name_of(Path::new("ouro_testlib.ouro")), None);
}

#[test]
fn library_modules_parse_and_import_only_internal_and_library_modules() {
    for n in library::names() {
        let src = library::source(n).expect("listed module has source");
        let parsed = crate::pipeline::parser::parse(FileId(0), src);
        assert!(parsed.diagnostics.is_empty(), "{n} parses cleanly");
        for imp in &parsed.module.imports {
            let (ImportKind::Module(p) | ImportKind::From { path: p, .. }) = &imp.kind;
            let d = p.dotted();
            assert!(
                d == "ouro_regex" || d == "ouro_macros" || library::source(&d).is_some(),
                "{n} imports only internal and library modules"
            );
        }
    }
}

#[test]
fn library_modules_check_cleanly() {
    use std::path::PathBuf;
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let imports: String = library::names()
        .iter()
        .map(|n| format!("import {n}\n"))
        .collect();
    let text = format!("{imports}\n\ndef main() -> None:\n    print(\"a\")\n");
    let read = |p: &Path| -> Result<String, String> {
        if p == Path::new("/proj/main.ouro") {
            Ok(text.clone())
        } else {
            Err("missing".to_string())
        }
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let found: Vec<&str> = a.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn staged_modules_parse_and_are_formatted() {
    for (n, src) in [
        ("core", include_str!("library/next/core.ouro")),
        ("dates", include_str!("library/next/dates.ouro")),
    ] {
        let formatted = crate::format_source(src).unwrap_or_else(|d| panic!("{n}: {d:?}"));
        assert_eq!(formatted, src, "{n} is formatted");
    }
}
