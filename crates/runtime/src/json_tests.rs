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

#[test]
fn writes_dates() {
    let mut out = String::new();
    write_date(&mut out, &crate::Date::of(2026, 2, 14).unwrap());
    assert_eq!(out, "\"2026-02-14\"");
    let mut out = String::new();
    let dt = crate::DateTime::of(2026, 2, 14, 9, 30, 0, 60).unwrap();
    write_datetime(&mut out, &dt);
    assert_eq!(out, "\"2026-02-14T09:30:00+01:00\"");
}

fn problems(p: Problems) -> Vec<(String, String)> {
    p.into_vec()
}

fn one(text: &str) -> Value {
    parse(text).unwrap()
}

#[test]
fn paths() {
    let mut p = Problems::new();
    assert_eq!(p.path(), "");
    p.add("root");
    p.push_field("author");
    p.push_field("handle");
    assert_eq!(p.path(), "author.handle");
    p.pop();
    p.pop();
    p.push_field("tags");
    p.push_index(1);
    p.add("bad");
    p.push_index(0);
    assert_eq!(p.path(), "tags[1][0]");
    p.pop();
    p.pop();
    p.missing("email");
    p.unknown_field("nick");
    p.unknown_case("Sq");
    assert_eq!(
        problems(p),
        vec![
            ("".into(), "root".into()),
            ("tags[1]".into(), "bad".into()),
            ("tags.email".into(), "missing".into()),
            ("tags.nick".into(), "unknown field".into()),
            ("tags".into(), "unknown case \"Sq\"".into()),
        ]
    );
}

#[test]
fn decodes_scalars_and_messages() {
    let mut p = Problems::new();
    assert_eq!(&*decode_str(&one("\"hi\""), &mut p).unwrap(), "hi");
    assert_eq!(decode_int(&one("-7"), &mut p), Some(-7));
    assert_eq!(decode_float(&one("2"), &mut p), Some(2.0));
    assert_eq!(decode_float(&one("2.5"), &mut p), Some(2.5));
    assert_eq!(decode_bool(&one("false"), &mut p), Some(false));
    assert!(p.is_empty());

    assert_eq!(decode_str(&one("1"), &mut p), None);
    assert_eq!(decode_int(&one("1.0"), &mut p), None);
    assert_eq!(decode_int(&one("1e2"), &mut p), None);
    assert_eq!(decode_int(&one("9223372036854775808"), &mut p), None);
    assert_eq!(decode_int(&one("\"1\""), &mut p), None);
    assert_eq!(decode_bool(&one("null"), &mut p), None);
    assert_eq!(decode_float(&one("[]"), &mut p), None);
    assert!(decode_int(&one("9223372036854775807"), &mut p).is_some());
    let msgs: Vec<String> = problems(p).into_iter().map(|(_, m)| m).collect();
    assert_eq!(
        msgs,
        [
            "expected a string, got a number",
            "expected an integer, got a fraction",
            "expected an integer, got a fraction",
            "out of range for int",
            "expected an integer, got a string",
            "expected a boolean, got null",
            "expected a number, got an array",
        ]
    );
}

#[test]
fn decodes_dates() {
    let mut p = Problems::new();
    assert!(decode_date(&one("\"2026-02-14\""), &mut p).is_some());
    assert!(decode_datetime(&one("\"2026-02-14T09:30:00Z\""), &mut p).is_some());
    assert!(decode_datetime(&one("\"2026-02-14T09:30:00-05:30\""), &mut p).is_some());
    assert!(p.is_empty());
    assert!(decode_date(&one("\"2026-02-30\""), &mut p).is_none());
    assert!(decode_date(&one("\"2026-2-3\""), &mut p).is_none());
    assert!(decode_datetime(&one("\"2026-02-14T09:30:00\""), &mut p).is_none());
    assert!(decode_datetime(&one("\"2026-02-14\""), &mut p).is_none());
    assert!(decode_date(&one("5"), &mut p).is_none());
    let msgs: Vec<String> = problems(p).into_iter().map(|(_, m)| m).collect();
    assert_eq!(msgs[0], "expected a date like \"2026-02-14\"");
    assert!(msgs[2].starts_with("expected a datetime like"));
    assert_eq!(msgs[4], "expected a string, got a number");
}

#[test]
fn objects() {
    let mut p = Problems::new();
    let v = one(r#"{"a": 1, "b": 2, "a": 3}"#);
    let fields = expect_object(&v, &mut p).unwrap();
    assert_eq!(field(fields, "a"), Some(&Value::Number("3".into())));
    assert_eq!(field(fields, "z"), None);
    reject_unknown(fields, &["a"], &mut p);
    assert!(expect_object(&one("[]"), &mut p).is_none());
    assert_eq!(
        problems(p),
        vec![
            ("b".into(), "unknown field".into()),
            ("".into(), "expected an object, got an array".into()),
        ]
    );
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
