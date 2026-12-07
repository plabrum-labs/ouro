use super::NAMES;

#[test]
fn names_match_the_runtime_module() {
    let src = include_str!("../../../../runtime/src/rust.rs");
    for (name, _) in NAMES {
        assert!(
            src.contains(&format!("pub type {name}"))
                || src
                    .lines()
                    .any(|l| l.starts_with("pub use") && l.contains(name)),
            "`{name}` missing from runtime/src/rust.rs"
        );
    }
    for l in src.lines().filter(|l| l.starts_with("pub type ")) {
        assert!(
            NAMES
                .iter()
                .any(|(n, _)| l.starts_with(&format!("pub type {n}<"))
                    || l.starts_with(&format!("pub type {n} "))),
            "{l}"
        );
    }
}
