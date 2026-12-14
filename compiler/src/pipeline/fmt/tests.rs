use super::*;

pub(crate) fn fmt(src: &str) -> String {
    format_source(src).unwrap_or_else(|d| panic!("{d:?}"))
}

#[test]
fn numbers() {
    assert_eq!(number("0XfF"), "0xFF");
    assert_eq!(number("0O17"), "0o17");
    assert_eq!(number("1E5"), "1e5");
    assert_eq!(number("1_000"), "1_000");
    assert_eq!(number("- 9223372036854775808"), "-9223372036854775808");
}

#[test]
fn refuses_syntax_errors() {
    assert!(format_source("def f(:\n").is_err());
}

#[test]
fn empty_file() {
    assert_eq!(fmt(""), "");
    assert_eq!(fmt("\n\n"), "");
    assert_eq!(fmt("# only\n\n\n\n# comments"), "# only\n\n\n# comments\n");
}

fn tree_shape(src: &str) -> String {
    let debug = format!(
        "{:#?}",
        crate::pipeline::parser::parse(crate::driver::span::FileId(0), src).tree
    );
    let mut out = String::new();
    let mut rest = debug.as_str();
    while let Some(i) = rest.find("Span {") {
        out.push_str(&rest[..i]);
        rest = &rest[i + rest[i..].find('}').unwrap() + 1..];
    }
    out + rest
}

/// `cases/NAME.in.ouro` formats to `NAME.out.ouro`, idempotently and without
/// changing the syntax tree. `UPDATE_SNAPSHOTS=1` rewrites the `.out.ouro` files.
#[test]
fn cases() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pipeline/fmt/cases");
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let input = entry.unwrap().path();
        let Some(name) = input.to_str().and_then(|p| p.strip_suffix(".in.ouro")) else {
            continue;
        };
        let out_path = format!("{name}.out.ouro");
        let src = std::fs::read_to_string(&input).unwrap();
        let once = fmt(&src);
        if fmt(&once) != once {
            failures.push(format!("{name}: not idempotent"));
        }
        if tree_shape(&src) != tree_shape(&once) {
            failures.push(format!("{name}: formatting changed the syntax tree"));
        }
        if update {
            std::fs::write(&out_path, &once).unwrap();
        } else if std::fs::read_to_string(&out_path).ok().as_deref() != Some(once.as_str()) {
            failures.push(format!("{name}: differs from {out_path}:\n{once}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
