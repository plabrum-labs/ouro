//! Runtime for `sql.ouro`: the values a statement binds and a row holds.
//!
//! Only built with the `orm` cargo feature.

use crate::rust::Opaque;
use crate::Str;

/// A SQL parameter or column.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Float(f64),
    Text(String),
    Null,
}

pub fn value_int(v: i64) -> crate::rust::Value {
    Opaque(Value::Int(v))
}

pub fn value_bool(v: bool) -> crate::rust::Value {
    Opaque(Value::Bool(v))
}

pub fn value_float(v: f64) -> crate::rust::Value {
    Opaque(Value::Float(v))
}

pub fn value_text(v: Str) -> crate::rust::Value {
    Opaque(Value::Text(v.to_string()))
}

pub fn value_null() -> crate::rust::Value {
    Opaque(Value::Null)
}

// Generated code converts a returned row with these. The column types are
// known to the compiler, so a mismatch is a bug, not a user error.

/// The `Int` in `v`.
pub fn int(v: Value) -> i64 {
    match v {
        Value::Int(i) => i,
        other => unreachable!("expected an integer column, got {other:?}"),
    }
}

/// The `Bool` in `v`; a driver without a boolean type gives an `Int` (0 is false).
pub fn boolean(v: Value) -> bool {
    match v {
        Value::Bool(b) => b,
        other => int(other) != 0,
    }
}

/// The `Float` in `v` (an `Int` is widened, as SQLite may store a whole
/// number that way).
pub fn float(v: Value) -> f64 {
    match v {
        Value::Float(f) => f,
        Value::Int(i) => i as f64,
        other => unreachable!("expected a real column, got {other:?}"),
    }
}

/// The `Text` in `v`.
pub fn text(v: Value) -> String {
    match v {
        Value::Text(s) => s,
        other => unreachable!("expected a text column, got {other:?}"),
    }
}

/// Whether `v` is `Null`.
pub fn is_null(v: &Value) -> bool {
    matches!(v, Value::Null)
}
