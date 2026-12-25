use super::*;

#[test]
fn names() {
    let dir = build_dir(Path::new("a/b/foo.ouro"));
    assert_eq!(dir.parent().unwrap(), Path::new("a/b/.ouro/build"));
    assert!(dir
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("foo_"));
    let dir = build_dir(Path::new("foo.ouro"));
    assert_eq!(dir.parent().unwrap(), Path::new("./.ouro/build"));
    assert_eq!(sanitize("My-Prog"), "my_prog");
    assert_eq!(sanitize("1x"), "p1x");
    let a = package_name(Path::new("/x/a/foo.ouro"));
    let b = package_name(Path::new("/x/b/foo.ouro"));
    assert!(a.starts_with("ouro_foo_") && a != b);
}

#[test]
fn probe_output_is_parsed_per_site() {
    use probe::{parse_output, SiteResult::*};
    let out = "0 ok\n2 err bad\\nline \\\\ end\nnoise\n9 ok\n";
    assert_eq!(
        parse_output(out, 4),
        [Ok, Missing, Err("bad\nline \\ end".to_string()), Missing]
    );
    assert_eq!(parse_output("", 2), [Missing, Missing]);
    assert_eq!(parse_output("1 err \n", 2)[1], Err(String::new()));
}

#[test]
fn database_features_follow_the_modules_used() {
    assert!(runtime_features("fn main() {}").is_empty());
    assert!(!manifest("p", &[], false).contains("features"));
    let orm = runtime_features("let r = ouro_rt::orm::query_at(s, q, p, &L);");
    assert_eq!(orm, ["orm"]);
    assert!(manifest("p", &orm, false).contains("features = [\"orm\"]"));
    let sqlite =
        runtime_features("ouro_rt::orm::begin_at(db, &L); ouro_rt::sqlite::connect_at(p, &L)");
    assert_eq!(sqlite, ["sqlite"]);
    assert!(manifest("p", &sqlite, false).contains("features = [\"sqlite\"]"));
    let postgres = runtime_features("ouro_rt::postgres::connect_at(u, &L)");
    assert_eq!(postgres, ["postgres"]);
}

#[test]
fn syntax_crate_only_for_macro_code() {
    assert!(!uses_syntax("fn main() { ::ouro_rt::print(&[]) }"));
    assert!(!manifest("p", &[], false).contains("ouro_syntax"));
    assert!(uses_syntax(
        "fn __serve() { ::ouro_syntax::macros::serve(expand) }"
    ));
    assert!(manifest("p", &[], true).contains("\nouro_syntax = { path = "));
}

#[test]
fn dev_builds_behave_like_release() {
    assert!(manifest("p", &[], false).contains(
        "\n[profile.dev]\npanic = \"abort\"\noverflow-checks = false\ndebug = \"line-tables-only\"\n"
    ));
}
