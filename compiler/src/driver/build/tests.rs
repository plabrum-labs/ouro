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

/// Deliberately broken generated code: the user sees the ICE message and
/// a log path, and none of the build output.
#[test]
fn broken_generated_code_is_an_internal_error() {
    let dir = std::env::temp_dir().join(format!("ouro-ice-test-{}", std::process::id()));
    let src = "fn main() { let x: i64 = \"not an int\"; }\n";
    let err = build(src, &dir, "ouro_ice_test").expect_err("must not build");
    let shown = err.to_string();
    assert!(shown.starts_with(ICE_MESSAGE), "{shown}");
    let BuildError::Ice { log } = &err else {
        panic!("expected an ICE, got {err:?}")
    };
    let details = std::fs::read_to_string(log).unwrap();
    assert!(details.contains("mismatched types"), "{details}");
    for rustc_ish in ["mismatched types", "error[E", "rustc", "-->", "i64"] {
        assert!(!shown.contains(rustc_ish), "{rustc_ish:?} leaked: {shown}");
    }
    let _ = std::fs::remove_dir_all(&dir);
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
    assert!(!manifest("p", false).contains("features"));
    assert!(uses_orm("let d = ouro_rt::orm::connect(\":memory:\", &L);"));
    assert!(manifest("p", true).contains("features = [\"orm\"]"));
}
