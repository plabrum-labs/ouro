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
use rusqlite::Connection;
use std::cell::RefCell;

// Generated code names these as `ouro_rt::orm::...`, which also tells the
// build to turn the `orm` feature on.
pub use crate::orm_query::{Frag, Mapped, Query};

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
    conn: Connection,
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
/// with foreign keys enforced. Returns its handle.
pub fn try_connect(path: &str) -> Result<i64, String> {
    let conn = Connection::open(path).map_err(|e| format!("can't open `{path}`: {e}"))?;
    conn.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(|e| err(&e))?;
    run(|reg| {
        reg.dbs.push(Db {
            conn,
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

/// Begin the request's session on the Router's database; an endpoint that
/// uses a session needs `db` to be set.
pub fn try_request_begin(db: Option<i64>) -> Result<i64, String> {
    match db {
        Some(db) => try_begin(db),
        None => Err("this endpoint uses a session, but the Router has no database".to_string()),
    }
}

/// See [`try_request_begin`].
pub fn request_begin(db: Option<i64>, loc: &Loc) -> i64 {
    or_trap(try_request_begin(db), loc)
}

/// End the request's session: commit below status 400, roll back otherwise.
pub fn try_request_end(session: i64, status: i64) -> Result<(), String> {
    if status < 400 {
        try_commit(session)
    } else {
        try_rollback(session)
    }
}

/// See [`try_request_end`].
pub fn request_end(session: i64, status: i64, loc: &Loc) {
    or_trap(try_request_end(session, status), loc);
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

/// A date as stored: `2026-02-14`.
pub fn date_text(d: &crate::Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

/// The date in a text column.
pub fn date(v: Value) -> crate::Date {
    let s = text(v);
    crate::json::parse_date(&s).unwrap_or_else(|| unreachable!("bad stored date `{s}`"))
}

/// The datetime in a text column.
pub fn datetime(v: Value) -> crate::DateTime {
    let s = text(v);
    crate::json::parse_datetime(&s).unwrap_or_else(|| unreachable!("bad stored datetime `{s}`"))
}

// ----- loaded relationships and row cursor ------------------------------------

/// A hidden struct slot holding a loaded relationship (`.load(...)`). Empty
/// until a query loads it, or when an optional relationship is `None`.
/// Equal to every other slot and prints nothing, so it never changes `==`
/// or output. The `Box` lets a model hold itself (`reply_to: Post | None`).
#[derive(Clone)]
pub struct Loaded<T>(Option<Box<T>>);

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Loaded(None)
    }
}

impl<T> PartialEq for Loaded<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<T> std::fmt::Debug for Loaded<T> {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

impl<T> crate::show::Show for Loaded<T> {
    fn show(&self, _: &mut String) {}
}

impl<T> Loaded<T> {
    /// A slot with nothing loaded (same as `Default`).
    pub fn empty() -> Loaded<T> {
        Loaded(None)
    }

    /// A slot holding `v`.
    pub fn new(v: T) -> Loaded<T> {
        Loaded(Some(Box::new(v)))
    }

    /// The loaded row. Unreachable in checked programs: the compiler
    /// rejects reads of relationships that aren't loaded.
    pub fn get(&self) -> &T {
        self.0.as_deref().expect("not loaded")
    }

    /// The loaded row of an optional relationship; `None` when it is NULL.
    pub fn get_opt(&self) -> Option<&T> {
        self.0.as_deref()
    }
}

/// One result row, read front to back by the generated decoders.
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

    /// Whether the next column is NULL (does not move).
    pub fn peek_null(&self) -> bool {
        is_null(&self.vals[self.pos])
    }

    /// Skip `n` columns.
    pub fn skip(&mut self, n: usize) {
        self.pos += n;
    }

    /// All columns not yet read (moves to the end).
    pub fn rest(&mut self) -> Vec<Value> {
        let out = self.vals[self.pos..].to_vec();
        self.pos = self.vals.len();
        out
    }

    /// Read the relationship `field` after the model's own columns, as the
    /// slot value: empty if `loads` doesn't load it or its id is NULL
    /// (the joined columns are skipped), else `decode` runs on the joined
    /// model's columns with the loads below it.
    pub fn relation<R>(
        &mut self,
        loads: &Loads,
        field: &str,
        decode: impl FnOnce(&mut Row, &Loads) -> R,
    ) -> Loaded<R> {
        let Some(child) = loads.child(field) else {
            return Loaded::empty();
        };
        if self.peek_null() {
            self.skip(child.width());
            return Loaded::empty();
        }
        Loaded::new(decode(self, child))
    }
}

/// The load tree of a query: the relationships loaded below one model, in
/// declaration order. The root has no field.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Loads {
    pub(crate) field: &'static str,
    pub(crate) order: usize,
    pub(crate) alias: &'static str,
    pub(crate) columns: Vec<&'static str>,
    pub(crate) children: Vec<Loads>,
}

impl Loads {
    /// The loads below `field`, if the query loads it.
    pub fn child(&self, field: &str) -> Option<&Loads> {
        self.children.iter().find(|c| c.field == field)
    }

    /// Columns this node reads: its own plus everything below.
    pub fn width(&self) -> usize {
        self.columns.len() + self.children.iter().map(Loads::width).sum::<usize>()
    }

    /// `alias.col` for every column below this node, in decode order.
    pub(crate) fn select_columns(&self, out: &mut Vec<String>) {
        for c in &self.children {
            out.extend(c.columns.iter().map(|col| format!("{}.{col}", c.alias)));
            c.select_columns(out);
        }
    }

    fn insert(&mut self, hop: &Hop) -> &mut Loads {
        if let Some(i) = self.children.iter().position(|c| c.field == hop.field) {
            return &mut self.children[i];
        }
        let node = Loads {
            field: hop.field,
            order: hop.order,
            alias: hop.alias,
            columns: hop.columns.to_vec(),
            children: Vec::new(),
        };
        let at = self.children.partition_point(|c| c.order < hop.order);
        self.children.insert(at, node);
        &mut self.children[at]
    }

    /// Add the path of `hops` below this node.
    pub(crate) fn add(&mut self, hops: &[Hop]) {
        let mut node = self;
        for h in hops {
            node = node.insert(h);
        }
    }
}

/// One step of a `.load` path, as the compiler writes it.
#[derive(Debug, Clone, Copy)]
pub struct Hop {
    /// The relationship field on the model it hangs off (`author`).
    pub field: &'static str,
    /// Position of the field among its model's fields; the decoder reads
    /// loaded relationships in this order.
    pub order: usize,
    /// LEFT JOIN: this hop or an earlier one on the path is optional.
    pub left: bool,
    pub table: &'static str,
    /// Join alias, `<from table or alias>_<field>`.
    pub alias: &'static str,
    /// Join condition, `posts_author.id = posts.author_id`.
    pub on: &'static str,
    /// The joined model's own columns, in decode order.
    pub columns: &'static [&'static str],
}
