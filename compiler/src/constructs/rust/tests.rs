use super::NAMES;

#[test]
fn names_match_the_runtime_module() {
    let src = include_str!("../../../../runtime/src/rust.rs");
    for (name, _) in NAMES {
        assert!(
            src.contains(&format!("pub type {name}")),
            "`{name}` missing from runtime/src/rust.rs"
        );
    }
    let exported = src.lines().filter(|l| l.starts_with("pub type ")).count();
    assert_eq!(exported, NAMES.len());
}
