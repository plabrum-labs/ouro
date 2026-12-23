//! The Postgres driver for `orm`: a [`Backend`] over the synchronous
//! `postgres` crate (no TLS) and the `connect` glue `postgres.ouro` declares.
//!
//! Only built with the `postgres` cargo feature; the generated program's
//! manifest turns it on when the program uses `ouro_rt::postgres::`.

use crate::orm::{self, Backend, ConnectionId};
use crate::rust::{Connection, Opaque};
use crate::sql::Value;
use crate::{Loc, Str};
use ::postgres::types::{to_sql_checked, FromSql, IsNull, ToSql, Type};
use ::postgres::{Client, NoTls};
use std::error::Error;
use std::mem::ManuallyDrop;

type BoxErr = Box<dyn Error + Sync + Send>;

/// Binds by the parameter's type: Postgres infers e.g. `length(c) = $1` as
/// INT4, so an `Int` must be narrowed to what the statement asks for.
impl ToSql for Value {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut ::postgres::types::private::BytesMut,
    ) -> Result<IsNull, BoxErr> {
        match self {
            Value::Null => Ok(IsNull::Yes),
            Value::Int(i) => match *ty {
                Type::INT2 => i16::try_from(*i)?.to_sql(ty, out),
                Type::INT4 => i32::try_from(*i)?.to_sql(ty, out),
                Type::INT8 => i.to_sql(ty, out),
                _ => Err(mismatch("an integer", ty)),
            },
            Value::Float(f) => match *ty {
                Type::FLOAT4 => (*f as f32).to_sql(ty, out),
                Type::FLOAT8 => f.to_sql(ty, out),
                _ => Err(mismatch("a float", ty)),
            },
            Value::Bool(b) => match *ty {
                Type::BOOL => b.to_sql(ty, out),
                _ => Err(mismatch("a bool", ty)),
            },
            Value::Text(s) => match *ty {
                Type::TEXT | Type::VARCHAR | Type::NAME => s.as_str().to_sql(ty, out),
                _ => Err(mismatch("a string", ty)),
            },
        }
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

fn mismatch(what: &str, ty: &Type) -> BoxErr {
    format!("can't bind {what} to a parameter of type {ty}").into()
}

/// Reads a column by its type.
impl<'a> FromSql<'a> for Value {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Value, BoxErr> {
        Ok(match *ty {
            Type::INT2 => Value::Int(i64::from(i16::from_sql(ty, raw)?)),
            Type::INT4 => Value::Int(i64::from(i32::from_sql(ty, raw)?)),
            Type::INT8 => Value::Int(i64::from_sql(ty, raw)?),
            Type::FLOAT4 => Value::Float(f64::from(f32::from_sql(ty, raw)?)),
            Type::FLOAT8 => Value::Float(f64::from_sql(ty, raw)?),
            Type::BOOL => Value::Bool(bool::from_sql(ty, raw)?),
            _ => Value::Text(String::from_sql(ty, raw)?),
        })
    }

    fn from_sql_null(_: &Type) -> Result<Value, BoxErr> {
        Ok(Value::Null)
    }

    fn accepts(ty: &Type) -> bool {
        matches!(
            *ty,
            Type::INT2
                | Type::INT4
                | Type::INT8
                | Type::FLOAT4
                | Type::FLOAT8
                | Type::BOOL
                | Type::TEXT
                | Type::VARCHAR
                | Type::NAME
        )
    }
}

fn err(e: &::postgres::Error) -> String {
    let mut msg = format!("database error: {e}");
    let mut source = e.source();
    while let Some(s) = source {
        msg.push_str(&format!(": {s}"));
        source = s.source();
    }
    msg
}

struct PostgresBackend {
    // Never dropped: the registry is thread-local, and closing a client during
    // thread teardown panics inside tokio. The OS closes the socket at exit.
    client: ManuallyDrop<Client>,
}

fn refs(params: &[Value]) -> Vec<&(dyn ToSql + Sync)> {
    params.iter().map(|p| p as &(dyn ToSql + Sync)).collect()
}

fn read_row(row: &::postgres::Row) -> Result<Vec<Value>, String> {
    (0..row.len())
        .map(|c| row.try_get::<_, Value>(c).map_err(|e| err(&e)))
        .collect()
}

impl Backend for PostgresBackend {
    fn begin(&mut self) -> Result<(), String> {
        self.client.batch_execute("BEGIN").map_err(|e| err(&e))
    }

    fn commit(&mut self) -> Result<(), String> {
        self.client.batch_execute("COMMIT").map_err(|e| err(&e))
    }

    fn rollback(&mut self) -> Result<(), String> {
        self.client.batch_execute("ROLLBACK").map_err(|e| err(&e))
    }

    fn exec(&mut self, sql: &str, params: &[Value]) -> Result<i64, String> {
        let stmt = self.client.prepare(sql).map_err(|e| err(&e))?;
        let n = self
            .client
            .execute(&stmt, &refs(params))
            .map_err(|e| err(&e))?;
        Ok(i64::try_from(n).unwrap_or(i64::MAX))
    }

    fn query(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Vec<Value>>, String> {
        let stmt = self.client.prepare(sql).map_err(|e| err(&e))?;
        let rows = self
            .client
            .query(&stmt, &refs(params))
            .map_err(|e| err(&e))?;
        rows.iter().map(read_row).collect()
    }

    fn insert_returning(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Value>, String> {
        let stmt = self.client.prepare(sql).map_err(|e| err(&e))?;
        let rows = self
            .client
            .query(&stmt, &refs(params))
            .map_err(|e| err(&e))?;
        let row = rows
            .first()
            .ok_or_else(|| "row no longer exists".to_string())?;
        read_row(row)
    }
}

/// Connect to `url` (a `postgresql://` URL or `key=value` string). A URL
/// opened before gives back the same connection.
pub fn try_connect(url: &str) -> Result<i64, String> {
    orm::try_register(&format!("postgres:{url}"), || {
        let client =
            Client::connect(url, NoTls).map_err(|e| format!("can't connect: {}", err(&e)))?;
        Ok(Box::new(PostgresBackend {
            client: ManuallyDrop::new(client),
        }))
    })
}

pub fn connect_at(url: Str, loc: &Loc) -> Connection {
    Opaque(ConnectionId(orm::or_trap(try_connect(&url), loc)))
}
