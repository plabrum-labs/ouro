//! Runtime for the `orm` library: database handles and sessions over a
//! [`Backend`] a driver module (`sqlite`) registers.
//!
//! Only built with the `orm` cargo feature; the generated program's manifest
//! turns it on when the program uses `ouro_rt::orm::` or `ouro_rt::sql::`.
//!
//! **Handles.** A driver's `connect` calls [`try_register`] and returns a db
//! handle; [`begin`] opens a session (one transaction) on a db and returns a
//! session handle. A db has at most one open session; a nested [`begin`]
//! traps. Handles live in thread-local tables, so they are only valid on the
//! thread that made them.
//!
//! **Errors.** Every public function takes a trailing `&Loc` and traps on
//! failure (SQL error, foreign key violation, bad handle, nested begin).
//! Each has a `try_*` twin returning `Result<_, String>`, which the tests use.
//!
//! **Zero rows.** [`exec`] returns the rows affected and leaves 0 to the
//! caller; [`exec_one`] traps with "row no longer exists" when nothing
//! matched, for `update` and `delete` of a single model.

use crate::sql::Value;
use crate::{trap, Loc};
use std::cell::RefCell;

// Generated code names these as `ouro_rt::orm::...`, which also tells the
// build to turn the `orm` feature on.
pub use crate::orm_glue::*;

/// What a database driver provides; `orm` keeps the handles and sessions.
pub trait Backend {
    fn begin(&mut self) -> Result<(), String>;
    fn commit(&mut self) -> Result<(), String>;
    fn rollback(&mut self) -> Result<(), String>;
    fn exec(&mut self, sql: &str, params: &[Value]) -> Result<i64, String>;
    fn query(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Vec<Value>>, String>;
    fn insert_returning(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Value>, String>;
}

struct Db {
    backend: Box<dyn Backend>,
    /// What it was opened with (driver and path or URL), so a second `connect` finds it.
    key: String,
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

/// Give a driver's backend a handle. A `key` registered before gives back the
/// same handle without calling `open`, so two `connect(":memory:")` share one
/// database.
pub fn try_register(
    key: &str,
    open: impl FnOnce() -> Result<Box<dyn Backend>, String>,
) -> Result<i64, String> {
    let known = run(|reg| Ok(reg.dbs.iter().position(|d| d.key == key)))?;
    if let Some(i) = known {
        return Ok(i64::try_from(i).unwrap_or(i64::MAX));
    }
    let backend = open()?;
    run(|reg| {
        reg.dbs.push(Db {
            backend,
            key: key.to_string(),
            session: None,
        });
        Ok(i64::try_from(reg.dbs.len() - 1).unwrap_or(i64::MAX))
    })
}

/// Start a transaction on `db`; returns the session handle.
pub fn try_begin(db: i64) -> Result<i64, String> {
    run(|reg| {
        let i = db_index(reg, db)?;
        if reg.dbs[i].session.is_some() {
            return Err("a session is already open on this database".to_string());
        }
        reg.dbs[i].backend.begin()?;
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

fn finish(session: i64, commit: bool) -> Result<(), String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        let backend = &mut reg.dbs[i].backend;
        let result = if commit {
            backend.commit()
        } else {
            backend.rollback()
        };
        // Deferred foreign key checks can make COMMIT fail with the
        // transaction still open; the session is over either way.
        if commit && result.is_err() {
            let _ = backend.rollback();
        }
        reg.sessions[usize::try_from(session).unwrap_or(0)] = None;
        reg.dbs[i].session = None;
        result
    })
}

/// Commit the session's transaction and end the session.
pub fn try_commit(session: i64) -> Result<(), String> {
    finish(session, true)
}

/// See [`try_commit`].
pub fn commit(session: i64, loc: &Loc) {
    or_trap(try_commit(session), loc);
}

/// Roll the session's transaction back and end the session.
pub fn try_rollback(session: i64) -> Result<(), String> {
    finish(session, false)
}

/// See [`try_rollback`].
pub fn rollback(session: i64, loc: &Loc) {
    or_trap(try_rollback(session), loc);
}

/// Run a statement (UPDATE, DELETE, ...) in `session`; returns rows affected.
pub fn try_exec(session: i64, sql: &str, params: &[Value]) -> Result<i64, String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        reg.dbs[i].backend.exec(sql, params)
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
        reg.dbs[i].backend.exec(sql, params)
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

/// Run a statement with a `RETURNING` clause (`INSERT ... RETURNING *`) and
/// return its one row. Errors if the statement returns no row.
pub fn try_insert_returning(
    session: i64,
    sql: &str,
    params: &[Value],
) -> Result<Vec<Value>, String> {
    run(|reg| {
        let i = session_db(reg, session)?;
        reg.dbs[i].backend.insert_returning(sql, params)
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
        reg.dbs[i].backend.query(sql, params)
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
