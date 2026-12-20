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
fn orm_feature_only_when_used() {
    assert!(!uses_orm("fn main() {}"));
    assert!(!manifest("p", false, false).contains("features"));
    assert!(uses_orm("let d = ouro_rt::orm::connect(\":memory:\", &L);"));
    assert!(manifest("p", true, false).contains("features = [\"orm\"]"));
}

#[test]
fn syntax_crate_only_for_macro_code() {
    assert!(!uses_syntax("fn main() { ::ouro_rt::print(&[]) }"));
    assert!(!manifest("p", false, false).contains("ouro_syntax"));
    assert!(uses_syntax(
        "fn __serve() { ::ouro_syntax::macros::serve(expand) }"
    ));
    assert!(manifest("p", false, true).contains("\nouro_syntax = { path = "));
}
