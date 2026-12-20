//! Runtime for the `orm` library: SQLite storage behind integer handles.
//!
//! Only built with the `orm` cargo feature; the generated program's manifest
//! turns it on when the program uses `ouro_rt::orm::`.
//!
//! **Handles.** [`connect`] returns a db handle; [`begin`] opens a session
//! (one transaction) on a db and returns a session handle. A db has at most
//! one open session; a nested [`begin`] traps. Handles live in thread-local
//! tables, so they are only valid on the thread that made them.
//!
//! **Errors.** Every public function takes a trailing `&Loc` and traps on
//! failure (SQL error, foreign key violation, bad handle, nested begin).
//! Each has a `try_*` twin returning `Result<_, String>`, which the tests use.
//!
//! **Zero rows.** [`exec`] returns the rows affected and leaves 0 to the
//! caller; [`exec_one`] traps with "row no longer exists" when nothing
//! matched, for `update` and `delete` of a single model.

use crate::{trap, Loc};
use rusqlite::types::{ToSql, ToSqlOutput, ValueRef};
use rusqlite::Connection as Sqlite;
use std::cell::RefCell;

// Generated code names these as `ouro_rt::orm::...`, which also tells the
// build to turn the `orm` feature on.
pub use crate::orm_glue::*;

/// A SQL parameter or column. `bool` is stored as `Int` 0/1.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    Text(String),
    Null,
}

impl ToSql for Value {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Value::Int(i) => ToSqlOutput::from(*i),
            Value::Float(f) => ToSqlOutput::from(*f),
            Value::Text(s) => ToSqlOutput::from(s.as_str()),
            Value::Null => ToSqlOutput::from(rusqlite::types::Null),
        })
    }
}

struct Db {
    conn: Sqlite,
    /// The path it was opened with, so a second `connect` finds it.
    path: String,
    /// The open session on this db, if any.
    session: Option<i64>,
}

#[derive(Default)]
struct Registry {
    dbs: Vec<Db>,
    /// Session handle -> db index; `None` once finished.
    sessions: Vec<Option<usize>>,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
}

fn err(e: &rusqlite::Error) -> String {
    format!("database error: {e}")
}

fn db_index(reg: &Registry, db: i64) -> Result<usize, String> {
    usize::try_from(db)
        .ok()
        .filter(|i| *i < reg.dbs.len())
        .ok_or_else(|| format!("invalid database handle {db}"))
}

fn session_db(reg: &Registry, session: i64) -> Result<usize, String> {
    usize::try_from(session)
        .ok()
        .and_then(|i| reg.sessions.get(i).copied().flatten())
        .ok_or_else(|| format!("session {session} is not open"))
}

fn run<T>(f: impl FnOnce(&mut Registry) -> Result<T, String>) -> Result<T, String> {
    REGISTRY.with(|r| f(&mut r.borrow_mut()))
}

pub(crate) fn or_trap<T>(r: Result<T, String>, loc: &Loc) -> T {
    r.unwrap_or_else(|msg| trap(&msg, loc))
}

/// Open the database at `path` (`":memory:"` for a private in-memory one)
/// with foreign keys enforced. Returns its handle. A path opened before gives
/// back the same connection, so two `connect(":memory:")` share one database.
pub fn try_connect(path: &str) -> Result<i64, String> {
    let known = run(|reg| Ok(reg.dbs.iter().position(|d| d.path == path)))?;
    if let Some(i) = known {
        return Ok(i64::try_from(i).unwrap_or(i64::MAX));
    }
    let conn = Sqlite::open(path).map_err(|e| format!("can't open `{path}`: {e}"))?;
    conn.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(|e| err(&e))?;
    run(|reg| {
        reg.dbs.push(Db {
            conn,
            path: path.to_string(),
            session: None,
        });
        Ok(i64::try_from(reg.dbs.len() - 1).unwrap_or(i64::MAX))
    })
}

/// See [`try_connect`].
pub fn connect(path: &str, loc: &Loc) -> i64 {
    or_trap(try_connect(path), loc)
}

/// Start a transaction on `db`; returns the session handle.
pub fn try_begin(db: i64) -> Result<i64, String> {
    run(|reg| {
        let i = db_index(reg, db)?;
        if reg.dbs[i].session.is_some() {
            return Err("a session is already open on this database".to_string());
        }
        reg.dbs[i]
            .conn
            .execute_batch("BEGIN")
            .map_err(|e| err(&e))?;
        let s = i64::try_from(reg.sessions.len()).unwrap_or(i64::MAX);
        reg.sessions.push(Some(i));
        reg.dbs[i].session = Some(s);
        Ok(s)
    })
}

/// See [`try_begin`].
pub fn begin(db: i64, loc: &Loc) -> i64 {
    or_trap(try_begin(db), loc)
}

fn finish(session: i64, sql: &str) -> Result<(), String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        let result = reg.dbs[i].conn.execute_batch(sql).map_err(|e| err(&e));
        // Deferred foreign key checks can make COMMIT fail with the
        // transaction still open; the session is over either way.
        if result.is_err() {
            let _ = reg.dbs[i].conn.execute_batch("ROLLBACK");
        }
        reg.sessions[usize::try_from(session).unwrap_or(0)] = None;
        reg.dbs[i].session = None;
        result
    })
}

/// Commit the session's transaction and end the session.
pub fn try_commit(session: i64) -> Result<(), String> {
    finish(session, "COMMIT")
}

/// See [`try_commit`].
pub fn commit(session: i64, loc: &Loc) {
    or_trap(try_commit(session), loc);
}

/// Roll the session's transaction back and end the session.
pub fn try_rollback(session: i64) -> Result<(), String> {
    finish(session, "ROLLBACK")
}

/// See [`try_rollback`].
pub fn rollback(session: i64, loc: &Loc) {
    or_trap(try_rollback(session), loc);
}

fn exec_on(reg: &Registry, i: usize, sql: &str, params: &[Value]) -> Result<i64, String> {
    let n = reg.dbs[i]
        .conn
        .execute(sql, rusqlite::params_from_iter(params))
        .map_err(|e| err(&e))?;
    Ok(i64::try_from(n).unwrap_or(i64::MAX))
}

/// Run a statement (UPDATE, DELETE, ...) in `session`; returns rows affected.
pub fn try_exec(session: i64, sql: &str, params: &[Value]) -> Result<i64, String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        exec_on(reg, i, sql, params)
    })
}

/// See [`try_exec`].
pub fn exec(session: i64, sql: &str, params: &[Value], loc: &Loc) -> i64 {
    or_trap(try_exec(session, sql, params), loc)
}

/// Run a statement directly on `db` outside any session (DDL such as
/// `CREATE TABLE`); returns rows affected.
pub fn try_exec_db(db: i64, sql: &str, params: &[Value]) -> Result<i64, String> {
    run(|reg| {
        let i = db_index(reg, db)?;
        exec_on(reg, i, sql, params)
    })
}

/// See [`try_exec_db`].
pub fn exec_db(db: i64, sql: &str, params: &[Value], loc: &Loc) -> i64 {
    or_trap(try_exec_db(db, sql, params), loc)
}

/// Like [`try_exec`] but errors with "row no longer exists" when no row matched.
pub fn try_exec_one(session: i64, sql: &str, params: &[Value]) -> Result<(), String> {
    match try_exec(session, sql, params)? {
        0 => Err("row no longer exists".to_string()),
        _ => Ok(()),
    }
}

/// See [`try_exec_one`].
pub fn exec_one(session: i64, sql: &str, params: &[Value], loc: &Loc) {
    or_trap(try_exec_one(session, sql, params), loc);
}

fn from_ref(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Int(i),
        ValueRef::Real(f) => Value::Float(f),
        ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::Text(String::from_utf8_lossy(b).into_owned()),
    }
}

/// Run a statement with a `RETURNING` clause (`INSERT ... RETURNING *`) and
/// return its one row. Errors if the statement returns no row.
pub fn try_insert_returning(
    session: i64,
    sql: &str,
    params: &[Value],
) -> Result<Vec<Value>, String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        let mut stmt = reg.dbs[i].conn.prepare(sql).map_err(|e| err(&e))?;
        let n = stmt.column_count();
        let mut rows = stmt
            .query(rusqlite::params_from_iter(params))
            .map_err(|e| err(&e))?;
        let row = rows
            .next()
            .map_err(|e| err(&e))?
            .ok_or_else(|| "row no longer exists".to_string())?;
        (0..n)
            .map(|c| row.get_ref(c).map(from_ref).map_err(|e| err(&e)))
            .collect()
    })
}

/// Run a `SELECT` in `session`; returns every row.
pub fn try_query_values(
    session: i64,
    sql: &str,
    params: &[Value],
) -> Result<Vec<Vec<Value>>, String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        let mut stmt = reg.dbs[i].conn.prepare(sql).map_err(|e| err(&e))?;
        let n = stmt.column_count();
        let mut rows = stmt
            .query(rusqlite::params_from_iter(params))
            .map_err(|e| err(&e))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| err(&e))? {
            let vals: Result<Vec<Value>, String> = (0..n)
                .map(|c| row.get_ref(c).map(from_ref).map_err(|e| err(&e)))
                .collect();
            out.push(vals?);
        }
        Ok(out)
    })
}

/// See [`try_insert_returning`].
pub fn insert_returning(session: i64, sql: &str, params: &[Value], loc: &Loc) -> Vec<Value> {
    or_trap(try_insert_returning(session, sql, params), loc)
}

/// `UPDATE ... RETURNING *`: same as [`insert_returning`]; a missing row
/// traps with "row no longer exists".
pub fn update_returning(session: i64, sql: &str, params: &[Value], loc: &Loc) -> Vec<Value> {
    insert_returning(session, sql, params, loc)
}

// ----- reading values back ------------------------------------------------------
//
// Generated code converts a returned row with these. The column types are
// known to the compiler, so a mismatch is a bug, not a user error.

/// The `Int` in `v`.
pub fn int(v: Value) -> i64 {
    match v {
        Value::Int(i) => i,
        other => unreachable!("expected an integer column, got {other:?}"),
    }
}

/// The `Int` in `v` as a `bool` (0 is false).
pub fn boolean(v: Value) -> bool {
    int(v) != 0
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

/// One result row, read front to back by the generated decoders.
#[derive(Clone)]
pub struct Row {
    vals: Vec<Value>,
    pos: usize,
}

impl Row {
    pub fn new(vals: Vec<Value>) -> Row {
        Row { vals, pos: 0 }
    }

    /// The next column.
    pub fn take(&mut self) -> Value {
        let v = self.vals[self.pos].clone();
        self.pos += 1;
        v
    }

    /// Skip `n` columns.
    pub fn skip(&mut self, n: usize) {
        self.pos += n;
    }
}
