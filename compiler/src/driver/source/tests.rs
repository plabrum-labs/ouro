use std::path::Path;

use super::library;
use crate::driver::span::FileId;

#[test]
fn library_finds_ouro_testlib() {
    let src = library::source("ouro_testlib").expect("ouro_testlib is embedded");
    assert!(src.contains("def greet"));
    assert!(library::source("no_such_module").is_none());
    assert!(library::names().contains(&"ouro_testlib"));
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
fn library_modules_parse_and_have_no_imports() {
    for n in library::names() {
        let src = library::source(n).expect("listed module has source");
        let parsed = crate::pipeline::parser::parse(FileId(0), src);
        assert!(parsed.diagnostics.is_empty(), "{n} parses cleanly");
        assert!(parsed.module.imports.is_empty(), "{n} has no imports");
        for line in src.lines() {
            let t = line.trim_start();
            assert!(
                !t.starts_with("import ") && !t.starts_with("from "),
                "{n} has an import line: {line}"
            );
        }
    }
}
