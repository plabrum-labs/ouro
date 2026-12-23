//! The SQLite driver for `orm`: a [`Backend`] over rusqlite and the `connect`
//! glue `sqlite.ouro` declares.
//!
//! Only built with the `sqlite` cargo feature; the generated program's
//! manifest turns it on when the program uses `ouro_rt::sqlite::`.

use crate::orm::{self, Backend, ConnectionId};
use crate::rust::{Connection, Opaque};
use crate::sql::Value;
use crate::{Loc, Str};
use rusqlite::types::{ToSql, ToSqlOutput, ValueRef};
use rusqlite::Connection as Sqlite;

impl ToSql for Value {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Value::Int(i) => ToSqlOutput::from(*i),
            Value::Bool(b) => ToSqlOutput::from(i64::from(*b)),
            Value::Float(f) => ToSqlOutput::from(*f),
            Value::Text(s) => ToSqlOutput::from(s.as_str()),
            Value::Null => ToSqlOutput::from(rusqlite::types::Null),
        })
    }
}

fn err(e: &rusqlite::Error) -> String {
    format!("database error: {e}")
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

struct SqliteBackend {
    conn: Sqlite,
}

impl Backend for SqliteBackend {
    fn begin(&mut self) -> Result<(), String> {
        self.conn.execute_batch("BEGIN").map_err(|e| err(&e))
    }

    fn commit(&mut self) -> Result<(), String> {
        self.conn.execute_batch("COMMIT").map_err(|e| err(&e))
    }

    fn rollback(&mut self) -> Result<(), String> {
        self.conn.execute_batch("ROLLBACK").map_err(|e| err(&e))
    }

    fn exec(&mut self, sql: &str, params: &[Value]) -> Result<i64, String> {
        let n = self
            .conn
            .execute(sql, rusqlite::params_from_iter(params))
            .map_err(|e| err(&e))?;
        Ok(i64::try_from(n).unwrap_or(i64::MAX))
    }

    fn query(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Vec<Value>>, String> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| err(&e))?;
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
    }

    fn insert_returning(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Value>, String> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| err(&e))?;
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
    }
}

/// Open the database at `path` (`":memory:"` for a private in-memory one)
/// with foreign keys enforced. Returns its handle. A path opened before gives
/// back the same connection.
pub fn try_connect(path: &str) -> Result<i64, String> {
    orm::try_register(&format!("sqlite:{path}"), || {
        let conn = Sqlite::open(path).map_err(|e| format!("can't open `{path}`: {e}"))?;
        conn.execute_batch("PRAGMA foreign_keys = ON")
            .map_err(|e| err(&e))?;
        Ok(Box::new(SqliteBackend { conn }))
    })
}

pub fn connect_at(path: Str, loc: &Loc) -> Connection {
    Opaque(ConnectionId(orm::or_trap(try_connect(&path), loc)))
}
