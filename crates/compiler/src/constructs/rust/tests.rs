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
            "`{name}` missing from crates/runtime/src/rust.rs"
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

#[test]
fn extern_def_is_only_for_shipped_modules() {
    let errors = crate::pipeline::sema::checker::tests::diags(
        "extern def f(x: int) -> int\n\n\ndef main() -> None:\n    pass\n",
    );
    assert_eq!(errors, ["`extern def` is only for shipped library modules"]);
}

#[test]
fn an_extern_def_cant_raise_a_fixed_error() {
    let errors = crate::pipeline::sema::checker::tests::diags(
        "record E:\n    n: int\n\n\nextern def f(x: int) -> int raises E\n\n\ndef main() -> None:\n    pass\n",
    );
    assert_eq!(
        errors,
        [
            "`extern def` is only for shipped library modules",
            "an `extern def` can raise only what its function parameters raise",
        ]
    );
}

#[test]
fn an_extern_def_passes_on_what_its_callback_raises() {
    let errors = crate::pipeline::sema::checker::tests::diags(
        "extern def f[E](g: fn(int) -> int raises E) -> int raises E\n\n\ndef main() -> None:\n    pass\n",
    );
    assert_eq!(errors, ["`extern def` is only for shipped library modules"]);
}

#[test]
fn an_extern_def_cant_lend() {
    let errors = crate::pipeline::sema::checker::tests::diags(
        "extern def f(x: int) -> int lends\n\n\ndef main() -> None:\n    pass\n",
    );
    assert_eq!(
        errors,
        [
            "`extern def` is only for shipped library modules",
            "an `extern def` can't lend: a runtime function returns its result",
        ]
    );
}

#[test]
fn an_extern_def_is_one_typed_call_into_the_runtime_module_of_its_file() {
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let src =
        "from sqlite import connect\n\n\ndef main() -> None:\n    db = connect(\":memory:\")\n"
            .to_string();
    let read = |p: &Path| -> Result<String, String> {
        (p == Path::new("/proj/main.ouro"))
            .then(|| src.clone())
            .ok_or_else(|| "missing".to_string())
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let rust = crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map);
    assert!(
        rust.contains("fn f_connect_at(v_path: ::ouro_rt::Str, __loc: &::ouro_rt::Loc) -> ::ouro_rt::rust::Connection { ::ouro_rt::sqlite::connect_at(v_path, __loc) }"),
        "{rust}"
    );
}

#[test]
fn a_call_in_a_lambda_names_its_own_location_not_the_hidden_one() {
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let src = "from ouro_testlib_loc import connections\n\n\ndef main() -> None:\n    cs = connections([\":memory:\"])\n";
    let read = |p: &Path| -> Result<String, String> {
        (p == Path::new("/proj/main.ouro"))
            .then(|| src.to_string())
            .ok_or_else(|| "missing".to_string())
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let rust = crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map);
    let lambda = rust
        .lines()
        .find(|l| l.contains("move |v_p: ::ouro_rt::Str|"))
        .expect("the lambda");
    assert!(
        lambda.contains("f_connect(v_p.clone(), &::ouro_rt::Loc {"),
        "{lambda}"
    );
    assert!(!lambda.contains("__loc"), "{lambda}");
}
