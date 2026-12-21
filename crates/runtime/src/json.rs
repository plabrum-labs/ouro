//! JSON for the compiler-generated `Json` contract.
//!
//! The generated `render` builds text with the `write_*` helpers (output like
//! Python's `json.dumps`) and `parse` reads text into a [`Value`].

use crate::{format_float, trap, Loc, Str};
use std::fmt::Write as _;

type Caller = Option<(&'static str, u32, u32)>;

thread_local! {
    static CALLER: std::cell::Cell<Caller> = const { std::cell::Cell::new(None) };
}

/// Make `loc` the place a trap in shipped code is reported at, until `leave`.
pub fn enter(loc: &Loc) -> Caller {
    CALLER.with(|c| c.replace(Some((loc.file, loc.line, loc.col))))
}

pub fn leave(previous: Caller) {
    CALLER.with(|c| c.set(previous));
}

/// The location `enter` set, or `fallback` outside a user's call.
pub fn caller(fallback: &Loc) -> Loc {
    match CALLER.with(std::cell::Cell::get) {
        Some((file, line, col)) => Loc { file, line, col },
        None => Loc {
            file: fallback.file,
            line: fallback.line,
            col: fallback.col,
        },
    }
}

// ----- values and parsing ------------------------------------------------------

/// A parsed JSON value. A number keeps its text so `1.0` isn't an integer.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    /// How a problem message names this kind of value: `a string`, `an object`.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "a boolean",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Array(_) => "an array",
            Value::Object(_) => "an object",
        }
    }
}

/// Text that isn't JSON: what went wrong and where (1-based, in characters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub what: String,
    pub line: usize,
    pub column: usize,
}

impl ParseError {
    /// `isn't JSON: <what> at line L, column C`.
    pub fn message(&self) -> String {
        format!(
            "isn't JSON: {} at line {}, column {}",
            self.what, self.line, self.column
        )
    }
}

const MAX_DEPTH: usize = 128;

/// Parse a whole text as one JSON value. Trailing text is an error.
pub fn parse(text: &str) -> Result<Value, ParseError> {
    let mut p = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
    };
    p.skip_ws();
    let v = p.value(0)?;
    p.skip_ws();
    if p.pos < p.bytes.len() {
        return Err(p.err_here("unexpected text after the value"));
    }
    Ok(v)
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

type PResult<T> = Result<T, ParseError>;

impl Parser<'_> {
    fn err_at(&self, pos: usize, what: impl Into<String>) -> ParseError {
        let before = self.text.get(..pos).unwrap_or("");
        let line = before.matches('\n').count() + 1;
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        ParseError {
            what: what.into(),
            line,
            column: before[start..].chars().count() + 1,
        }
    }

    fn err_here(&self, what: impl Into<String>) -> ParseError {
        self.err_at(self.pos, what)
    }

    /// An error for the character at the cursor, or for the end of the text.
    fn unexpected(&self) -> ParseError {
        match self.text[self.pos..].chars().next() {
            None => self.err_here("unexpected end of text"),
            Some(c) => self.err_here(format!("unexpected character {c:?}")),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn literal(&mut self, word: &str, v: Value) -> PResult<Value> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(v)
        } else {
            // Point at the first character that differs.
            let same = self.bytes[self.pos..]
                .iter()
                .zip(word.as_bytes())
                .take_while(|(a, b)| a == b)
                .count();
            self.pos += same;
            Err(self.unexpected())
        }
    }

    fn value(&mut self, depth: usize) -> PResult<Value> {
        if depth > MAX_DEPTH {
            return Err(self.err_here("nested too deeply"));
        }
        match self.peek() {
            Some(b'n') => self.literal("null", Value::Null),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'[') => self.array(depth),
            Some(b'{') => self.object(depth),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.unexpected()),
        }
    }

    fn array(&mut self, depth: usize) -> PResult<Value> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b']') {
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_ws();
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            if self.eat(b',') {
                continue;
            }
            if self.eat(b']') {
                return Ok(Value::Array(items));
            }
            return Err(self.expected("`,` or `]`"));
        }
    }

    fn object(&mut self, depth: usize) -> PResult<Value> {
        self.pos += 1;
        let mut fields = Vec::new();
        self.skip_ws();
        if self.eat(b'}') {
            return Ok(Value::Object(fields));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.expected("a string key"));
            }
            let key = self.string()?;
            self.skip_ws();
            if !self.eat(b':') {
                return Err(self.expected("`:`"));
            }
            self.skip_ws();
            fields.push((key, self.value(depth + 1)?));
            self.skip_ws();
            if self.eat(b',') {
                continue;
            }
            if self.eat(b'}') {
                return Ok(Value::Object(fields));
            }
            return Err(self.expected("`,` or `}`"));
        }
    }

    fn expected(&self, what: &str) -> ParseError {
        match self.text[self.pos..].chars().next() {
            None => self.err_here(format!("expected {what}, found the end of the text")),
            Some(c) => self.err_here(format!("expected {what}, found {c:?}")),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> PResult<Value> {
        let start = self.pos;
        self.eat(b'-');
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(self.err_here("numbers can't have leading zeros"));
                }
            }
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.err_here("expected a digit")),
        }
        if self.eat(b'.') && self.digits() == 0 {
            return Err(self.err_here("expected a digit after the decimal point"));
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return Err(self.err_here("expected a digit in the exponent"));
            }
        }
        Ok(Value::Number(self.text[start..self.pos].to_string()))
    }

    fn hex4(&mut self) -> PResult<u32> {
        let mut n = 0u32;
        for _ in 0..4 {
            let d = match self.peek() {
                Some(b @ b'0'..=b'9') => b - b'0',
                Some(b @ b'a'..=b'f') => b - b'a' + 10,
                Some(b @ b'A'..=b'F') => b - b'A' + 10,
                _ => return Err(self.err_here("expected four hex digits after \\u")),
            };
            n = n * 16 + u32::from(d);
            self.pos += 1;
        }
        Ok(n)
    }

    fn string(&mut self) -> PResult<String> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        loop {
            let Some(c) = self.text[self.pos..].chars().next() else {
                return Err(self.err_here("unterminated string"));
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    let esc_at = self.pos;
                    self.pos += 1;
                    let Some(e) = self.peek() else {
                        return Err(self.err_here("unterminated string"));
                    };
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.unicode_escape(esc_at)?),
                        _ => return Err(self.err_at(esc_at, "invalid escape")),
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err(self.err_here("control character in string"));
                }
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    /// After `\u`: one escape, joining a surrogate pair into one character.
    fn unicode_escape(&mut self, esc_at: usize) -> PResult<char> {
        let hi = self.hex4()?;
        if (0xDC00..0xE000).contains(&hi) {
            return Err(self.err_at(esc_at, "unpaired surrogate"));
        }
        if !(0xD800..0xDC00).contains(&hi) {
            return Ok(char::from_u32(hi).expect("not a surrogate"));
        }
        if !self.bytes[self.pos..].starts_with(b"\\u") {
            return Err(self.err_at(esc_at, "unpaired surrogate"));
        }
        self.pos += 2;
        let lo = self.hex4()?;
        if !(0xDC00..0xE000).contains(&lo) {
            return Err(self.err_at(esc_at, "unpaired surrogate"));
        }
        let code = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
        Ok(char::from_u32(code).expect("a valid pair"))
    }
}

// ----- writing -----------------------------------------------------------------

/// `null`.
pub fn write_null(out: &mut String) {
    out.push_str("null");
}

/// `true` or `false`.
pub fn write_bool(out: &mut String, b: bool) {
    out.push_str(if b { "true" } else { "false" });
}

/// An integer.
pub fn write_int(out: &mut String, n: i64) {
    let _ = write!(out, "{n}");
}

/// A float as Ouro shows it (`1.0`, `1e+16`), which is also valid JSON.
/// `nan` and infinities can't be written: that traps.
pub fn write_float(out: &mut String, x: f64, loc: &Loc) {
    if x.is_nan() {
        trap("can't encode nan as JSON", loc);
    }
    if x.is_infinite() {
        let what = if x < 0.0 { "-inf" } else { "inf" };
        trap(&format!("can't encode {what} as JSON"), loc);
    }
    format_float(x, out);
}

/// A quoted string with RFC 8259 escapes. Non-ASCII is written as is.
pub fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Between items of an array or object: `", "`, except before the first.
pub fn write_sep(out: &mut String, index: usize) {
    if index > 0 {
        out.push_str(", ");
    }
}

/// An object key and its `": "`.
pub fn write_key(out: &mut String, index: usize, key: &str) {
    write_sep(out, index);
    write_str(out, key);
    out.push_str(": ");
}

pub fn camel_text(text: Str) -> Str {
    Str::from(camel(&text))
}

/// `like_count` becomes `likeCount`. A single `_` between two letters or
/// digits is dropped and the character after it is uppercased.
pub fn camel(name: &str) -> String {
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

// ----- problems ----------------------------------------------------------------

/// The problems found while decoding text, each as (path, message).
#[derive(Default)]
pub struct Problems {
    found: Vec<(String, String)>,
}

impl Problems {
    pub fn new() -> Problems {
        Problems::default()
    }

    /// Record the text-isn't-JSON problem at the root.
    pub fn not_json(&mut self, e: &ParseError) {
        self.found.push((String::new(), e.message()));
    }

    /// Every problem so far as (path, message), in the order found.
    pub fn into_vec(self) -> Vec<(String, String)> {
        self.found
    }
}
