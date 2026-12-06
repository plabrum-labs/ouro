//! Routing for the `web` library's `handle`: which group a path belongs to,
//! and the path segments after the group's prefix.

use crate::json::Value;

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
