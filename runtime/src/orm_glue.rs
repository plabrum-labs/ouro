//! The SQLite functions an Ouro library calls through `rust_call("orm::name", ...)`.
//! Plain values and the opaque handles `Connection`, `Session`, `Row` and `Value`;
//! the `_at` ones take a trailing `&Loc` and trap there on a database error.

use crate::orm::{self, Row, Value};
use crate::Loc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Connection(i64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Session(i64);

pub fn connection_handle(c: Connection) -> i64 {
    c.0
}

pub fn session_handle(s: Session) -> i64 {
    s.0
}

pub fn connection_from_handle(h: i64) -> Connection {
    Connection(h)
}

pub fn session_from_handle(h: i64) -> Session {
    Session(h)
}

pub fn connect_at(path: String, loc: &Loc) -> Connection {
    Connection(orm::connect(&path, loc))
}

pub fn begin_at(db: Connection, loc: &Loc) -> Session {
    Session(orm::begin(db.0, loc))
}

pub fn commit_at(s: Session, loc: &Loc) {
    orm::commit(s.0, loc);
}

pub fn rollback_at(s: Session, loc: &Loc) {
    orm::rollback(s.0, loc);
}

pub fn exec_at(s: Session, sql: String, params: Vec<Value>, loc: &Loc) -> i64 {
    orm::exec(s.0, &sql, &params, loc)
}

pub fn exec_db_at(db: Connection, sql: String, params: Vec<Value>, loc: &Loc) -> i64 {
    orm::exec_db(db.0, &sql, &params, loc)
}

pub fn exec_one_at(s: Session, sql: String, params: Vec<Value>, loc: &Loc) {
    orm::exec_one(s.0, &sql, &params, loc);
}

pub fn insert_at(s: Session, sql: String, params: Vec<Value>, loc: &Loc) -> Row {
    Row::new(orm::insert_returning(s.0, &sql, &params, loc))
}

pub fn update_at(s: Session, sql: String, params: Vec<Value>, loc: &Loc) -> Row {
    Row::new(orm::update_returning(s.0, &sql, &params, loc))
}

pub fn query_at(s: Session, sql: String, params: Vec<Value>, loc: &Loc) -> Vec<Row> {
    orm::or_trap(orm::try_query_values(s.0, &sql, &params), loc)
        .into_iter()
        .map(Row::new)
        .collect()
}

pub fn value_int(v: i64) -> Value {
    Value::Int(v)
}

pub fn value_bool(v: bool) -> Value {
    Value::Int(i64::from(v))
}

pub fn value_float(v: f64) -> Value {
    Value::Float(v)
}

pub fn value_text(v: String) -> Value {
    Value::Text(v)
}

pub fn value_null() -> Value {
    Value::Null
}

pub fn row_value(row: Row, column: i64) -> Value {
    let mut row = row;
    row.skip(usize::try_from(column).unwrap_or(0));
    row.take()
}

pub fn row_int(row: Row, column: i64) -> i64 {
    orm::int(row_value(row, column))
}

pub fn row_bool(row: Row, column: i64) -> bool {
    orm::boolean(row_value(row, column))
}

pub fn row_float(row: Row, column: i64) -> f64 {
    orm::float(row_value(row, column))
}

pub fn row_text(row: Row, column: i64) -> String {
    orm::text(row_value(row, column))
}

pub fn row_is_null(row: Row, column: i64) -> bool {
    orm::is_null(&row_value(row, column))
}
