//! Routing for the `web` library's `handle`: which group a path belongs to,
//! and the path segments after the group's prefix.

use crate::json::{expect_array, expect_object, field, reject_unknown, Problems, Value};

/// The segments of `path`: split on `/`, empty segments dropped, each
/// percent-decoded. A query string (`?...`) is not part of the path.
pub fn segments(path: &str) -> Vec<String> {
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(percent_decode)
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The group whose prefix starts `path` on a segment boundary, with the
/// segments after it. With several, the longest prefix wins (the first of
/// equals). Returns the index into `prefixes`.
pub fn find(prefixes: &[&str], path: &str) -> Option<(usize, Vec<String>)> {
    let parts = segments(path);
    let mut best: Option<(usize, usize)> = None;
    for (i, prefix) in prefixes.iter().enumerate() {
        let p = segments(prefix);
        if parts.starts_with(&p) && best.is_none_or(|(_, n)| p.len() > n) {
            best = Some((i, p.len()));
        }
    }
    let (i, n) = best?;
    Some((i, parts[n..].to_vec()))
}

/// A path segment as the JSON value the id's decoder reads: a number when it
/// looks like an integer (and the id is an `int`), otherwise a string, so
/// that the decoder's own message says what was wrong.
pub fn id_value(int: bool, segment: &str) -> Value {
    let digits = segment.strip_prefix('-').unwrap_or(segment);
    if int && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        Value::Number(segment.to_string())
    } else {
        Value::String(segment.to_string())
    }
}

// ----- request sorts ---------------------------------------------------------

/// `like_count` becomes `likeCount`, per `Names.Camel` (see the compiler's
/// `json/names.rs`, which this mirrors).
fn camel(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let joins = c == '_'
            && i > 0
            && chars[i - 1].is_alphanumeric()
            && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        if joins {
            out.extend(chars[i + 1].to_uppercase());
            i += 2;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// A dotted column name as written on the wire: camelCase per segment when
/// `camel_names`.
fn wire_column(name: &str, camel_names: bool) -> String {
    if camel_names {
        name.split('.').map(camel).collect::<Vec<_>>().join(".")
    } else {
        name.to_string()
    }
}

/// Decode a request's optional `sorts` value: a list of
/// `{"column": str, "direction"?: "asc" | "desc"}`. Returns indices into
/// `allowed` (Ouro dotted names) with a descending flag. Problems go into
/// `p`, and the result is `None` if there were any.
pub fn decode_sorts(
    value: &Value,
    allowed: &[&str],
    camel_names: bool,
    p: &mut Problems,
) -> Option<Vec<(usize, bool)>> {
    let items = expect_array(value, p)?;
    let wire: Vec<String> = allowed
        .iter()
        .map(|a| wire_column(a, camel_names))
        .collect();
    let mut out: Vec<(usize, bool)> = Vec::new();
    let mut ok = true;
    for (i, item) in items.iter().enumerate() {
        p.push_index(i);
        match decode_sort(item, &wire, p) {
            Some(s) => out.push(s),
            None => ok = false,
        }
        p.pop();
    }
    ok.then_some(out)
}

/// Decode a request's optional `search` value: `null` or a string.
/// The text is trimmed; empty means no search (`None`). Any other type is a
/// problem in `p`, and the result is `None`.
pub fn decode_search(value: &Value, p: &mut Problems) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        _ => {
            p.wrong_kind("a string or null", value);
            None
        }
    }
}

fn decode_sort(item: &Value, wire: &[String], p: &mut Problems) -> Option<(usize, bool)> {
    let fields = expect_object(item, p)?;
    reject_unknown(fields, &["column", "direction"], p);
    let mut ok = fields
        .iter()
        .all(|(k, _)| k == "column" || k == "direction");
    let mut index: Option<usize> = None;
    match field(fields, "column") {
        None => {
            p.missing("column");
            ok = false;
        }
        Some(Value::String(name)) => {
            index = wire.iter().position(|w| w == name);
            if index.is_none() {
                p.push_field("column");
                p.add(&format!(
                    "unknown column \"{name}\", expected one of {}",
                    wire.join(", ")
                ));
                p.pop();
                ok = false;
            }
        }
        Some(other) => {
            p.push_field("column");
            p.wrong_kind("a string", other);
            p.pop();
            ok = false;
        }
    }
    let mut desc = false;
    match field(fields, "direction") {
        None => {}
        Some(Value::String(d)) if d == "asc" => {}
        Some(Value::String(d)) if d == "desc" => desc = true,
        Some(Value::String(d)) => {
            p.push_field("direction");
            p.add(&format!(
                "unknown direction \"{d}\", expected \"asc\" or \"desc\""
            ));
            p.pop();
            ok = false;
        }
        Some(other) => {
            p.push_field("direction");
            p.wrong_kind("a string", other);
            p.pop();
            ok = false;
        }
    }
    if ok {
        index.map(|i| (i, desc))
    } else {
        None
    }
}
