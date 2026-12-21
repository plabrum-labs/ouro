use super::json::*;

fn err(text: &str) -> String {
    parse(text).expect_err("should not parse").message()
}

#[test]
fn parses_values() {
    assert_eq!(parse(" null ").unwrap(), Value::Null);
    assert_eq!(parse("true").unwrap(), Value::Bool(true));
    assert_eq!(parse("1.0").unwrap(), Value::Number("1.0".into()));
    assert_eq!(parse("-0.5e+3").unwrap(), Value::Number("-0.5e+3".into()));
    assert_eq!(
        parse(r#"{"a": [1, "x"], "b": {}}"#).unwrap(),
        Value::Object(vec![
            (
                "a".into(),
                Value::Array(vec![Value::Number("1".into()), Value::String("x".into())])
            ),
            ("b".into(), Value::Object(vec![])),
        ])
    );
}

#[test]
fn string_escapes() {
    assert_eq!(
        parse(r#""a\n\"\\\/é😀é""#).unwrap(),
        Value::String("a\n\"\\/é😀é".into())
    );
    assert!(err(r#""\ud83d""#).contains("unpaired surrogate"));
    assert!(err(r#""\ude00""#).contains("unpaired surrogate"));
    assert!(err(r#""\x""#).contains("invalid escape"));
    assert!(err("\"a\nb\"").contains("control character"));
    assert!(err("\"abc").contains("unterminated string"));
}

#[test]
fn errors_have_line_and_column() {
    assert_eq!(
        err(""),
        "isn't JSON: unexpected end of text at line 1, column 1"
    );
    assert_eq!(
        err("{\"a\": 1,\n  oops}"),
        "isn't JSON: expected a string key, found 'o' at line 2, column 3"
    );
    assert_eq!(
        err("[1, 2] x"),
        "isn't JSON: unexpected text after the value at line 1, column 8"
    );
    assert_eq!(
        err("[\"é\", ?]"),
        "isn't JSON: unexpected character '?' at line 1, column 7"
    );
    assert!(err("nul").contains("end of text"));
    assert!(err("[1 2]").contains("expected `,` or `]`"));
    assert!(err(&"[".repeat(500)).contains("nested too deeply"));
}

#[test]
fn numbers_are_strict() {
    for bad in ["01", "1.", ".5", "+1", "1e", "-", "0x10", "NaN"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn writes_like_python() {
    let mut out = String::new();
    out.push('{');
    write_key(&mut out, 0, "a");
    write_int(&mut out, 1);
    write_key(&mut out, 1, "b");
    out.push('[');
    write_int(&mut out, 1);
    write_sep(&mut out, 1);
    write_null(&mut out);
    write_sep(&mut out, 2);
    write_bool(&mut out, true);
    out.push_str("]}");
    assert_eq!(out, r#"{"a": 1, "b": [1, null, true]}"#);
}

#[test]
fn writes_strings_and_floats() {
    let mut out = String::new();
    write_str(&mut out, "q\"\\\n\t\u{1}é😀/");
    assert_eq!(out, "\"q\\\"\\\\\\n\\t\\u0001é😀/\"");
    for (x, want) in [(1.0, "1.0"), (0.1, "0.1"), (1e16, "1e+16"), (-2.5, "-2.5")] {
        let mut out = String::new();
        let loc = crate::Loc {
            file: "t",
            line: 1,
            col: 1,
        };
        write_float(&mut out, x, &loc);
        assert_eq!(out, want);
        assert!(parse(&out).is_ok());
    }
}

fn problems(p: Problems) -> Vec<(String, String)> {
    p.into_vec()
}

#[test]
fn not_json_problem() {
    let mut p = Problems::new();
    p.not_json(&parse("{").unwrap_err());
    assert_eq!(
        problems(p),
        vec![(
            "".into(),
            "isn't JSON: expected a string key, found the end of the text at line 1, column 2"
                .into()
        )]
    );
}
