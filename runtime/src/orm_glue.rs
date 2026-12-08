//! The SQLite functions `orm.ouro` declares with `extern def`.
//! They take and return Ouro representations (`Str`, `List`) and the opaque
//! handles `Connection`, `Session`, `Row` and `Value`; the `_at` ones take a
//! trailing `&Loc` and trap there on a database error.

use crate::orm;
use crate::rust::{Connection, Opaque, Row, Session, Value};
use crate::{List, Loc, Str};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConnectionId(i64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionId(i64);

fn params(p: &List<Value>) -> Vec<orm::Value> {
    p.as_slice().iter().map(|v| v.0.clone()).collect()
}

pub fn connect_at(path: Str, loc: &Loc) -> Connection {
    Opaque(ConnectionId(orm::connect(&path, loc)))
}

pub fn begin_at(db: Connection, loc: &Loc) -> Session {
    Opaque(SessionId(orm::begin(db.0 .0, loc)))
}

pub fn commit_at(s: Session, loc: &Loc) {
    orm::commit(s.0 .0, loc);
}

pub fn rollback_at(s: Session, loc: &Loc) {
    orm::rollback(s.0 .0, loc);
}

pub fn exec_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> i64 {
    orm::exec(s.0 .0, &sql, &params(&p), loc)
}

pub fn exec_db_at(db: Connection, sql: Str, p: List<Value>, loc: &Loc) -> i64 {
    orm::exec_db(db.0 .0, &sql, &params(&p), loc)
}

pub fn insert_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> Row {
    Opaque(orm::Row::new(orm::insert_returning(
        s.0 .0,
        &sql,
        &params(&p),
        loc,
    )))
}

pub fn update_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> Row {
    Opaque(orm::Row::new(orm::update_returning(
        s.0 .0,
        &sql,
        &params(&p),
        loc,
    )))
}

pub fn query_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> List<Row> {
    let rows = orm::or_trap(orm::try_query_values(s.0 .0, &sql, &params(&p)), loc);
    List::from_vec(rows.into_iter().map(|r| Opaque(orm::Row::new(r))).collect())
}

pub fn value_int(v: i64) -> Value {
    Opaque(orm::Value::Int(v))
}

pub fn value_bool(v: bool) -> Value {
    Opaque(orm::Value::Int(i64::from(v)))
}

pub fn value_float(v: f64) -> Value {
    Opaque(orm::Value::Float(v))
}

pub fn value_text(v: Str) -> Value {
    Opaque(orm::Value::Text(v.to_string()))
}

pub fn value_null() -> Value {
    Opaque(orm::Value::Null)
}

/// An `int`, `bool`, `float` or `str` (an id type is its `int`), or one of
/// them or `None` as `T | None`; any other type binds as NULL.
pub fn value_of<V: 'static>(x: V) -> Value {
    fn scalar(a: &dyn std::any::Any) -> Option<orm::Value> {
        if let Some(v) = a.downcast_ref::<i64>() {
            Some(orm::Value::Int(*v))
        } else if let Some(v) = a.downcast_ref::<bool>() {
            Some(orm::Value::Int(i64::from(*v)))
        } else if let Some(v) = a.downcast_ref::<f64>() {
            Some(orm::Value::Float(*v))
        } else {
            a.downcast_ref::<Str>()
                .map(|v| orm::Value::Text(v.to_string()))
        }
    }
    fn optional<T: 'static>(a: &dyn std::any::Any) -> Option<orm::Value> {
        let o = a.downcast_ref::<Option<T>>()?;
        Some(
            o.as_ref()
                .and_then(|v| scalar(v))
                .unwrap_or(orm::Value::Null),
        )
    }
    let a: &dyn std::any::Any = &x;
    Opaque(
        scalar(a)
            .or_else(|| optional::<i64>(a))
            .or_else(|| optional::<bool>(a))
            .or_else(|| optional::<f64>(a))
            .or_else(|| optional::<Str>(a))
            .unwrap_or(orm::Value::Null),
    )
}

fn column(row: &Row, column: i64) -> orm::Value {
    let mut row = row.0.clone();
    row.skip(usize::try_from(column).unwrap_or(0));
    row.take()
}

pub fn row_int(row: Row, c: i64) -> i64 {
    orm::int(column(&row, c))
}

pub fn row_bool(row: Row, c: i64) -> bool {
    orm::boolean(column(&row, c))
}

pub fn row_float(row: Row, c: i64) -> f64 {
    orm::float(column(&row, c))
}

pub fn row_text(row: Row, c: i64) -> Str {
    Str::from(orm::text(column(&row, c)))
}

pub fn row_is_null(row: Row, c: i64) -> bool {
    orm::is_null(&column(&row, c))
}

pub fn not_loaded_at(what: Str, loc: &Loc) -> ! {
    crate::trap(&format!("`{what}` isn't loaded"), loc)
}
