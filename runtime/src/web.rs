//! Routing for the `web` library's `handle`: which group a path belongs to,
//! and the path segments after the group's prefix.

use crate::json::{
    decode_date, decode_float, decode_int, expect_array, expect_object, field, reject_unknown,
    Problems, Value,
};
use crate::Date;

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

// ----- request filters ---------------------------------------------------------

/// What a filter column accepts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FilterKind {
    /// A `str` column: `text`, or `enum` with any strings.
    Text,
    /// A payload-free enum: `enum`, checked against these case names.
    Enum(&'static [&'static str]),
    /// An `int` (`int: true`) or `float`: `range`.
    Range { int: bool },
    /// A `Date`: `date`.
    Date,
    /// A `DateTime`: `date`, whole UTC days.
    DateTime,
    /// A `bool`: `boolean`.
    Boolean,
    /// A model id: `enum` with ids, JSON ints (`int: true`) or strings.
    Ids { int: bool },
}

/// A filter column: its Ouro dotted name (`author.handle`), kind, and
/// whether `null` filters are accepted too (`T | None`).
#[derive(Clone, Copy, Debug)]
pub struct FilterCol {
    pub name: &'static str,
    pub kind: FilterKind,
    pub nullable: bool,
}

/// The `operation` of a `text` filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextOp {
    Equals,
    Contains,
    StartsWith,
    EndsWith,
}

/// One decoded filter. Dates are inclusive bounds; for `DateTime` they
/// cover whole UTC days.
#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    Text(TextOp, String),
    Strings(Vec<String>),
    Ints(Vec<i64>),
    IntRange(Option<i64>, Option<i64>),
    FloatRange(Option<f64>, Option<f64>),
    Date(Option<Date>, Option<Date>),
    DateTime(Option<Date>, Option<Date>),
    Boolean(bool),
    IsNull(bool),
}

const OPERATIONS: [(&str, TextOp); 4] = [
    ("equals", TextOp::Equals),
    ("contains", TextOp::Contains),
    ("starts_with", TextOp::StartsWith),
    ("ends_with", TextOp::EndsWith),
];

const FILTER_TYPES: [&str; 6] = ["text", "enum", "range", "date", "boolean", "null"];

fn accepted_types(col: &FilterCol) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = match col.kind {
        FilterKind::Text => vec!["text", "enum"],
        FilterKind::Enum(_) | FilterKind::Ids { .. } => vec!["enum"],
        FilterKind::Range { .. } => vec!["range"],
        FilterKind::Date | FilterKind::DateTime => vec!["date"],
        FilterKind::Boolean => vec!["boolean"],
    };
    if col.nullable {
        v.push("null");
    }
    v
}

/// Decode a request's optional `filters` value: a list of
/// `{"type", "column", ...}` objects (see the plan in
/// `docs/plans/listing-filters.md`). Returns the column index into `cols`
/// with each filter. Every problem goes into `p`, and the result is `None`
/// if there were any.
pub fn decode_filters(
    value: &Value,
    cols: &[FilterCol],
    camel_names: bool,
    p: &mut Problems,
) -> Option<Vec<(usize, Filter)>> {
    let items = expect_array(value, p)?;
    let wire: Vec<String> = cols
        .iter()
        .map(|c| wire_column(c.name, camel_names))
        .collect();
    let mut out: Vec<(usize, Filter)> = Vec::new();
    let mut ok = true;
    for (i, item) in items.iter().enumerate() {
        p.push_index(i);
        match decode_filter(item, cols, &wire, camel_names, p) {
            Some(f) => out.push(f),
            None => ok = false,
        }
        p.pop();
    }
    ok.then_some(out)
}

/// A required string field; a problem (and `None`) if missing or not one.
fn string_field<'a>(
    fields: &'a [(String, Value)],
    name: &str,
    p: &mut Problems,
) -> Option<&'a str> {
    match field(fields, name) {
        None => {
            p.missing(name);
            None
        }
        Some(Value::String(s)) => Some(s),
        Some(other) => {
            p.push_field(name);
            p.wrong_kind("a string", other);
            p.pop();
            None
        }
    }
}

fn decode_filter(
    item: &Value,
    cols: &[FilterCol],
    wire: &[String],
    camel_names: bool,
    p: &mut Problems,
) -> Option<(usize, Filter)> {
    let fields = expect_object(item, p)?;
    let kind = string_field(fields, "type", p);
    let column = string_field(fields, "column", p);
    let mut ok = kind.is_some() && column.is_some();
    let mut index: Option<usize> = None;
    if let Some(name) = column {
        index = wire.iter().position(|w| w == name);
        if index.is_none() {
            p.push_field("column");
            let allowed = if wire.is_empty() {
                "this listing has no filter columns".to_string()
            } else {
                format!("expected one of {}", wire.join(", "))
            };
            p.add(&format!(
                "unknown or not a filter column \"{name}\", {allowed}"
            ));
            p.pop();
            ok = false;
        }
    }
    let mut known: Vec<&str> = vec!["type", "column"];
    let mut ty: Option<&str> = None;
    if let Some(t) = kind {
        if FILTER_TYPES.contains(&t) {
            ty = Some(t);
            known.extend(match t {
                "text" => &["operation", "value"][..],
                "enum" => &["values"][..],
                "range" | "date" => &["start", "finish"][..],
                "boolean" => &["value"][..],
                _ if camel_names => &["isNull"][..],
                _ => &["is_null"][..],
            });
        } else {
            p.push_field("type");
            p.add(&format!(
                "unknown filter type \"{t}\", expected one of {}",
                FILTER_TYPES.join(", ")
            ));
            p.pop();
            ok = false;
        }
    }
    if ty.is_some() {
        reject_unknown(fields, &known, p);
        ok &= fields.iter().all(|(k, _)| known.contains(&k.as_str()));
    }
    let (Some(i), Some(ty)) = (index, ty) else {
        return None;
    };
    let col = &cols[i];
    let accepted = accepted_types(col);
    if !accepted.contains(&ty) {
        p.push_field("type");
        p.add(&format!(
            "column \"{}\" does not accept a \"{ty}\" filter, expected one of {}",
            wire[i],
            accepted.join(", ")
        ));
        p.pop();
        return None;
    }
    let filter = match ty {
        "text" => decode_text_filter(fields, p),
        "enum" => decode_enum_filter(fields, col, p),
        "range" => decode_range_filter(fields, col, p),
        "date" => decode_date_filter(fields, col, p),
        "boolean" => decode_bool_filter(fields, "value", Filter::Boolean, p),
        _ => decode_bool_filter(
            fields,
            if camel_names { "isNull" } else { "is_null" },
            Filter::IsNull,
            p,
        ),
    };
    if ok {
        filter.map(|f| (i, f))
    } else {
        None
    }
}

fn decode_text_filter(fields: &[(String, Value)], p: &mut Problems) -> Option<Filter> {
    let mut op: Option<TextOp> = None;
    match field(fields, "operation") {
        None => p.missing("operation"),
        Some(Value::String(s)) => {
            op = OPERATIONS.iter().find(|(n, _)| n == s).map(|(_, o)| *o);
            if op.is_none() {
                p.push_field("operation");
                let names: Vec<&str> = OPERATIONS.iter().map(|(n, _)| *n).collect();
                p.add(&format!(
                    "unknown operation \"{s}\", expected one of {}",
                    names.join(", ")
                ));
                p.pop();
            }
        }
        Some(other) => {
            p.push_field("operation");
            p.wrong_kind("a string", other);
            p.pop();
        }
    }
    let value = string_field(fields, "value", p);
    Some(Filter::Text(op?, value?.to_string()))
}

fn decode_bool_filter(
    fields: &[(String, Value)],
    key: &str,
    make: fn(bool) -> Filter,
    p: &mut Problems,
) -> Option<Filter> {
    match field(fields, key) {
        None => {
            p.missing(key);
            None
        }
        Some(Value::Bool(b)) => Some(make(*b)),
        Some(other) => {
            p.push_field(key);
            p.wrong_kind("a boolean", other);
            p.pop();
            None
        }
    }
}

fn decode_enum_filter(
    fields: &[(String, Value)],
    col: &FilterCol,
    p: &mut Problems,
) -> Option<Filter> {
    let values = match field(fields, "values") {
        None => {
            p.missing("values");
            return None;
        }
        Some(v) => {
            p.push_field("values");
            let items = expect_array(v, p);
            p.pop();
            items?
        }
    };
    p.push_field("values");
    let mut ok = true;
    let mut strings: Vec<String> = Vec::new();
    let mut ints: Vec<i64> = Vec::new();
    for (i, v) in values.iter().enumerate() {
        p.push_index(i);
        match (col.kind, v) {
            (FilterKind::Ids { int: true }, Value::Number(_)) => match decode_int(v, p) {
                Some(n) => ints.push(n),
                None => ok = false,
            },
            (FilterKind::Ids { int: true }, Value::String(s)) => match s.parse::<i64>() {
                Ok(n) => ints.push(n),
                Err(_) => {
                    p.add(&format!("malformed id \"{s}\", expected an integer"));
                    ok = false;
                }
            },
            (FilterKind::Ids { int: true }, _) => {
                p.wrong_kind("an integer id", v);
                ok = false;
            }
            (FilterKind::Ids { int: false }, Value::String(s)) => strings.push(s.clone()),
            (FilterKind::Ids { int: false }, _) => {
                p.wrong_kind("a string id", v);
                ok = false;
            }
            (FilterKind::Enum(cases), Value::String(s)) => {
                if cases.contains(&s.as_str()) {
                    strings.push(s.clone());
                } else {
                    p.add(&format!(
                        "unknown case \"{s}\", expected one of {}",
                        cases.join(", ")
                    ));
                    ok = false;
                }
            }
            (_, Value::String(s)) => strings.push(s.clone()),
            _ => {
                p.wrong_kind("a string", v);
                ok = false;
            }
        }
        p.pop();
    }
    p.pop();
    if !ok {
        return None;
    }
    Some(match col.kind {
        FilterKind::Ids { int: true } => Filter::Ints(ints),
        _ => Filter::Strings(strings),
    })
}

/// An optional bound: absent or `null` is open.
fn bound<T>(
    fields: &[(String, Value)],
    key: &str,
    decode: fn(&Value, &mut Problems) -> Option<T>,
    p: &mut Problems,
    ok: &mut bool,
) -> Option<T> {
    match field(fields, key) {
        None | Some(Value::Null) => None,
        Some(v) => {
            p.push_field(key);
            let r = decode(v, p);
            p.pop();
            *ok &= r.is_some();
            r
        }
    }
}

fn decode_range_filter(
    fields: &[(String, Value)],
    col: &FilterCol,
    p: &mut Problems,
) -> Option<Filter> {
    let mut ok = true;
    let (filter, inverted) = if matches!(col.kind, FilterKind::Range { int: true }) {
        let s = bound(fields, "start", decode_int, p, &mut ok);
        let f = bound(fields, "finish", decode_int, p, &mut ok);
        (
            Filter::IntRange(s, f),
            matches!((s, f), (Some(a), Some(b)) if a > b),
        )
    } else {
        let s = bound(fields, "start", decode_float, p, &mut ok);
        let f = bound(fields, "finish", decode_float, p, &mut ok);
        (
            Filter::FloatRange(s, f),
            matches!((s, f), (Some(a), Some(b)) if a > b),
        )
    };
    if inverted {
        p.push_field("start");
        p.add("start is after finish");
        p.pop();
        ok = false;
    }
    ok.then_some(filter)
}

fn decode_date_filter(
    fields: &[(String, Value)],
    col: &FilterCol,
    p: &mut Problems,
) -> Option<Filter> {
    let mut ok = true;
    let s = bound(fields, "start", decode_date, p, &mut ok);
    let f = bound(fields, "finish", decode_date, p, &mut ok);
    if let (Some(a), Some(b)) = (s, f) {
        if a > b {
            p.push_field("start");
            p.add("start is after finish");
            p.pop();
            ok = false;
        }
    }
    if !ok {
        return None;
    }
    Some(if matches!(col.kind, FilterKind::DateTime) {
        Filter::DateTime(s, f)
    } else {
        Filter::Date(s, f)
    })
}

/// The request headers as the `(name, value)` list of a `Request`.
pub fn header_pairs(headers: &[(String, String)]) -> crate::List<(crate::Str, crate::Str)> {
    crate::List::from_vec(
        headers
            .iter()
            .map(|(k, v)| (crate::Str::from(k.as_str()), crate::Str::from(v.as_str())))
            .collect(),
    )
}

/// The status and body the server writes for a `Response`; a status outside `u16` becomes 500.
pub fn response_parts(status: i64, body: &str) -> (u16, String) {
    (u16::try_from(status).unwrap_or(500), body.to_string())
}
