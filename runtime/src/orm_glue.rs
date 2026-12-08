//! The SQLite functions an Ouro library calls through `rust_call("orm::name", ...)`.
//! They take and return Ouro representations (`Str`, `List`) and the opaque
//! handles `Connection`, `Session`, `Row` and `Value`; the `_at` ones take a
//! trailing `&Loc` and trap there on a database error.

use crate::orm::{self, Row, Value};
use crate::{List, Loc, Nullable, Str};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Connection(i64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Session(i64);

impl Nullable for Connection {}
impl Nullable for Session {}
impl Nullable for Row {}
impl Nullable for Value {}

fn params(p: &List<Value>) -> Vec<Value> {
    p.as_slice().to_vec()
}

pub fn connect_at(path: Str, loc: &Loc) -> Connection {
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

pub fn exec_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> i64 {
    orm::exec(s.0, &sql, &params(&p), loc)
}

pub fn exec_db_at(db: Connection, sql: Str, p: List<Value>, loc: &Loc) -> i64 {
    orm::exec_db(db.0, &sql, &params(&p), loc)
}

pub fn insert_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> Row {
    Row::new(orm::insert_returning(s.0, &sql, &params(&p), loc))
}

pub fn update_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> Row {
    Row::new(orm::update_returning(s.0, &sql, &params(&p), loc))
}

pub fn query_at(s: Session, sql: Str, p: List<Value>, loc: &Loc) -> List<Row> {
    let rows = orm::or_trap(orm::try_query_values(s.0, &sql, &params(&p)), loc);
    List::from_vec(rows.into_iter().map(Row::new).collect())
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

pub fn value_text(v: Str) -> Value {
    Value::Text(v.to_string())
}

pub fn value_null() -> Value {
    Value::Null
}

fn column(row: &Row, column: i64) -> Value {
    let mut row = row.clone();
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
