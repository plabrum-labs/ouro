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
