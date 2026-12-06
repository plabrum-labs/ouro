//! `Query<T>`: a query built up at runtime from SQL fragments the compiler
//! fixed at compile time. Placeholders are plain `?`, numbered by position,
//! so fragments can be concatenated freely as long as their `params` are
//! kept in the same order as their text.
//!
//! **Order of parameters** in the SQL a query renders: the selected column,
//! join `ON` clauses are plain text (no params), `WHERE`, `ORDER BY`,
//! `LIMIT`, `OFFSET`.
//!
//! **Decoding.** `all` and `first` take a `decode(&mut Row, &Loads) -> T`
//! closure. The `Row` yields the model's columns in order, then, for each
//! relationship the query loads (in declaration order), the joined model's
//! columns; `Row::relation` reads one such relationship through the `Loads`
//! tree. After `select` the row is one value.
//!
//! **Loading.** `query.load(&[Hop, ...])` takes one relationship path, one
//! `Hop` per step (see [`Hop`]). It adds the joins (deduplicated by alias,
//! so a `where` on the same path shares them) and records the path in the
//! load tree. The SELECT list is the model's columns followed by each
//! loaded table's columns (`alias.col`) in tree order. `count`, `exists`,
//! `update` and `delete` keep the joins but not the extra columns; `select`
//! drops the load tree.
//!
//! **Traps.** A negative `limit` or `offset` traps; every function has a
//! `try_*` twin returning `Result<_, String>` for tests.

use crate::orm::{or_trap, try_exec, try_query_values, Hop, Loads, Row, Value};
use crate::show::Show;
use crate::web::{Filter, TextOp};
use crate::Date;
use crate::{Func, Loc};
use std::fmt;
use std::marker::PhantomData;

/// A piece of SQL with its `?` parameters, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frag {
    pub sql: String,
    pub params: Vec<Value>,
}

impl Frag {
    /// Text with no parameters.
    pub fn new(sql: &str) -> Frag {
        Frag {
            sql: sql.to_string(),
            params: Vec::new(),
        }
    }

    /// Text with parameters (one per `?` in `sql`).
    pub fn with(sql: &str, params: Vec<Value>) -> Frag {
        Frag {
            sql: sql.to_string(),
            params,
        }
    }

    /// A single `?` carrying `v`.
    pub fn value(v: Value) -> Frag {
        Frag::with("?", vec![v])
    }

    /// `template` with each `{n}` replaced by `args[n]`, params in the order
    /// the placeholders appear (an argument used twice sends its params
    /// twice).
    pub fn fill(template: &str, args: &[Frag]) -> Frag {
        let mut out = Frag::default();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            out.sql.push_str(&rest[..open]);
            let close = rest[open..].find('}').map_or(rest.len(), |c| open + c);
            let n: usize = rest[open + 1..close].parse().expect("a `{n}` placeholder");
            out.push(args[n].clone());
            rest = &rest[(close + 1).min(rest.len())..];
        }
        out.sql.push_str(rest);
        out
    }

    /// An ORDER BY term for a listing: `col ASC NULLS LAST` or
    /// `col DESC NULLS LAST`.
    pub fn order_term(frag: Frag, desc: bool) -> Frag {
        let dir = if desc { "DESC" } else { "ASC" };
        Frag::suffix(frag, &format!(" {dir} NULLS LAST"))
    }

    /// One search hit: `COALESCE(instr(lower(col), lower(?)) > 0, 0)`, with
    /// `text` bound. 1 when the column contains `text` (ASCII case folded,
    /// `%` and `_` literal), else 0, also for a NULL column.
    pub fn search_hit(col: Frag, text: &str) -> Frag {
        Frag::fill(
            "COALESCE(instr(lower({0}), lower({1})) > 0, 0)",
            &[col, Frag::value(Value::Text(text.to_string()))],
        )
    }

    /// A request filter on `col` as a condition. Values are bound, never
    /// interpolated. Text `contains`, `starts_with` and `ends_with` lower
    /// both sides (ASCII case folded, `%` and `_` literal); `equals` is
    /// exact. An empty id or enum list matches nothing. Date bounds are
    /// inclusive; for a `DateTime` column they cover whole UTC days.
    pub fn filter(col: Frag, f: &Filter) -> Frag {
        let text = |s: &str| Frag::value(Value::Text(s.to_string()));
        let lower = |x: Frag| Frag::fill("lower({0})", &[x]);
        let bounds = |lo: Option<Frag>, hi: Option<Frag>| -> Frag {
            let parts: Vec<Frag> = lo.into_iter().chain(hi).collect();
            if parts.is_empty() {
                Frag::new("1")
            } else {
                Frag::fill("({0})", &[Frag::join(" AND ", parts)])
            }
        };
        let cmp = |op: &str, v: Frag| Frag::fill(&format!("({{0}} {op} {{1}})"), &[col.clone(), v]);
        match f {
            Filter::Text(TextOp::Equals, s) => cmp("=", text(s)),
            Filter::Text(TextOp::Contains, s) => Frag::contains(lower(col), lower(text(s))),
            Filter::Text(TextOp::StartsWith, s) => Frag::starts_with(lower(col), lower(text(s))),
            Filter::Text(TextOp::EndsWith, s) => Frag::ends_with(lower(col), lower(text(s))),
            Filter::Strings(vs) => Frag::in_list(
                col.clone(),
                vs.iter().map(|v| Value::Text(v.clone())).collect(),
                false,
            ),
            Filter::Ints(vs) => Frag::in_list(
                col.clone(),
                vs.iter().map(|v| Value::Int(*v)).collect(),
                false,
            ),
            Filter::IntRange(lo, hi) => bounds(
                lo.map(|v| cmp(">=", Frag::value(Value::Int(v)))),
                hi.map(|v| cmp("<=", Frag::value(Value::Int(v)))),
            ),
            Filter::FloatRange(lo, hi) => bounds(
                lo.map(|v| cmp(">=", Frag::value(Value::Float(v)))),
                hi.map(|v| cmp("<=", Frag::value(Value::Float(v)))),
            ),
            Filter::Date(lo, hi) => bounds(
                lo.map(|d| cmp(">=", text(&crate::orm::date_text(&d)))),
                hi.map(|d| cmp("<=", text(&crate::orm::date_text(&d)))),
            ),
            Filter::DateTime(lo, hi) => {
                let day = |d: &Date| text(&crate::orm::date_text(d));
                bounds(
                    lo.map(|d| {
                        Frag::fill(
                            "(julianday({0}) >= julianday({1}))",
                            &[col.clone(), day(&d)],
                        )
                    }),
                    hi.map(|d| {
                        Frag::fill(
                            "(julianday({0}) < julianday({1}) + 1)",
                            &[col.clone(), day(&d)],
                        )
                    }),
                )
            }
            Filter::Boolean(b) => cmp("=", Frag::value(Value::Int(i64::from(*b)))),
            Filter::IsNull(true) => Frag::fill("({0} IS NULL)", std::slice::from_ref(&col)),
            Filter::IsNull(false) => Frag::fill("({0} IS NOT NULL)", std::slice::from_ref(&col)),
        }
    }

    fn suffix(mut frag: Frag, text: &str) -> Frag {
        frag.sql.push_str(text);
        frag
    }

    /// `subject.contains(arg)`: `instr(s, a) > 0`.
    pub fn contains(subject: Frag, arg: Frag) -> Frag {
        Frag::fill("(instr({0}, {1}) > 0)", &[subject, arg])
    }

    /// `subject.startswith(arg)`; true for an empty `arg`.
    pub fn starts_with(subject: Frag, arg: Frag) -> Frag {
        Frag::fill("(substr({0}, 1, length({1})) = {1})", &[subject, arg])
    }

    /// `subject.endswith(arg)`; true for an empty `arg`.
    pub fn ends_with(subject: Frag, arg: Frag) -> Frag {
        Frag::fill(
            "(length({0}) >= length({1}) AND substr({0}, length({0}) - length({1}) + 1) = {1})",
            &[subject, arg],
        )
    }

    /// `(lhs op rhs)`.
    pub fn binary(lhs: Frag, op: &str, rhs: Frag) -> Frag {
        let mut f = Frag::new("(");
        f.push(lhs);
        f.sql.push(' ');
        f.sql.push_str(op);
        f.sql.push(' ');
        f.push(rhs);
        f.sql.push(')');
        f
    }

    /// `(inner)`.
    pub fn paren(inner: Frag) -> Frag {
        Frag {
            sql: format!("({})", inner.sql),
            params: inner.params,
        }
    }

    /// `prefix inner` (for example `NOT`, `-`).
    pub fn prefix(prefix: &str, inner: Frag) -> Frag {
        Frag {
            sql: format!("{prefix} {}", inner.sql),
            params: inner.params,
        }
    }

    /// `inner DESC`, for `order_by`.
    pub fn desc(mut inner: Frag) -> Frag {
        inner.sql.push_str(" DESC");
        inner
    }

    /// `name(arg1, arg2, ...)`.
    pub fn call(name: &str, args: Vec<Frag>) -> Frag {
        let mut f = Frag::join(", ", args);
        f.sql = format!("{name}({})", f.sql);
        f
    }

    /// Append `other` (text and params).
    pub fn push(&mut self, other: Frag) {
        self.sql.push_str(&other.sql);
        self.params.extend(other.params);
    }

    /// The fragments separated by `sep`, params in order.
    pub fn join(sep: &str, parts: Vec<Frag>) -> Frag {
        let mut out = Frag::default();
        for (i, p) in parts.into_iter().enumerate() {
            if i > 0 {
                out.sql.push_str(sep);
            }
            out.push(p);
        }
        out
    }

    /// `operand IN (?, ?, ...)`, or `0` for an empty list (`1` when
    /// `negated`). `operand` is evaluated even then only if it has no
    /// params; an empty list drops it.
    pub fn in_list(operand: Frag, values: Vec<Value>, negated: bool) -> Frag {
        if values.is_empty() {
            return Frag::new(if negated { "1" } else { "0" });
        }
        let marks = vec!["?"; values.len()].join(", ");
        let op = if negated { "NOT IN" } else { "IN" };
        Frag {
            sql: format!("({} {op} ({marks}))", operand.sql),
            params: operand.params.into_iter().chain(values).collect(),
        }
    }

    /// `operand IN (SELECT ...)` with the subquery embedded.
    pub fn in_query<U>(operand: Frag, sub: &Query<U>, negated: bool) -> Frag {
        let op = if negated { "NOT IN" } else { "IN" };
        let s = sub.subquery();
        Frag {
            sql: format!("({} {op} ({}))", operand.sql, s.sql),
            params: operand.params.into_iter().chain(s.params).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Join {
    left: bool,
    table: &'static str,
    alias: &'static str,
    on: String,
}

/// A query on one table. `T` is the row type (the model, or the column type
/// after `select`); no value of `T` is stored.
pub struct Query<T> {
    session: i64,
    table: &'static str,
    columns: Vec<&'static str>,
    joins: Vec<Join>,
    loads: Loads,
    wheres: Vec<Frag>,
    orders: Vec<Frag>,
    limit: Option<i64>,
    offset: Option<i64>,
    selected: Option<Frag>,
    _row: PhantomData<fn() -> T>,
}

// Manual impls: derives would demand `T: Clone` and so on.
impl<T> Clone for Query<T> {
    fn clone(&self) -> Self {
        Query {
            session: self.session,
            table: self.table,
            columns: self.columns.clone(),
            joins: self.joins.clone(),
            loads: self.loads.clone(),
            wheres: self.wheres.clone(),
            orders: self.orders.clone(),
            limit: self.limit,
            offset: self.offset,
            selected: self.selected.clone(),
            _row: PhantomData,
        }
    }
}

impl<T> PartialEq for Query<T> {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session
            && self.table == other.table
            && self.columns == other.columns
            && self.joins == other.joins
            && self.loads == other.loads
            && self.wheres == other.wheres
            && self.orders == other.orders
            && self.limit == other.limit
            && self.offset == other.offset
            && self.selected == other.selected
    }
}

impl<T> fmt::Debug for Query<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = self.render(self.select_list(true));
        write!(f, "Query({:?}, {:?})", r.sql, r.params)
    }
}

impl<T> Show for Query<T> {
    fn show(&self, out: &mut String) {
        out.push_str(&format!("{self:?}"));
    }
}

fn check_nonneg(what: &str, n: i64) -> Result<i64, String> {
    if n < 0 {
        Err(format!("{what} must not be negative, got {n}"))
    } else {
        Ok(n)
    }
}

impl<T> Query<T> {
    /// `session.query(Model)`: `SELECT table.c1, table.c2 ... FROM table`.
    pub fn new(session: i64, table: &'static str, columns: &[&'static str]) -> Query<T> {
        Query {
            session,
            table,
            columns: columns.to_vec(),
            joins: Vec::new(),
            loads: Loads::default(),
            wheres: Vec::new(),
            orders: Vec::new(),
            limit: None,
            offset: None,
            selected: None,
            _row: PhantomData,
        }
    }

    /// Add `AND cond`.
    pub fn where_(mut self, cond: Frag) -> Query<T> {
        self.wheres.push(cond);
        self
    }

    /// Add a join unless one with `alias` exists. `on` is the join
    /// condition text, for example `posts_author.id = posts.author_id`.
    pub fn join(
        mut self,
        left: bool,
        table: &'static str,
        alias: &'static str,
        on: &str,
    ) -> Query<T> {
        if !self.joins.iter().any(|j| j.alias == alias) {
            self.joins.push(Join {
                left,
                table,
                alias,
                on: on.to_string(),
            });
        }
        self
    }

    /// Load the relationship at the end of `path` (one `Hop` per step):
    /// add its joins and its place in the load tree.
    pub fn load(mut self, path: &[Hop]) -> Query<T> {
        for h in path {
            self = self.join(h.left, h.table, h.alias, h.on);
        }
        self.loads.add(path);
        self
    }

    /// Replace the order. Each fragment is a column expression, with
    /// ` DESC` appended for descending (`Frag::new("... DESC")`).
    pub fn order_by(mut self, orders: Vec<Frag>) -> Query<T> {
        self.orders = orders;
        self
    }

    /// For a listing: the order becomes `first`, then the query's own order
    /// terms, then `<table>.id` ascending as a tiebreak.
    pub fn listing_order(mut self, first: Vec<Frag>) -> Query<T> {
        let mut orders = first;
        orders.append(&mut self.orders);
        orders.push(Frag::new(&format!("{}.id ASC", self.table)));
        self.orders = orders;
        self
    }

    /// Search `cols` for `text`: keep rows where any column matches, and
    /// return the rank term (hits summed, `DESC`) for `listing_order`. With
    /// no columns the query is unchanged and the rank is a constant.
    pub fn search(self, cols: &[Frag], text: &str) -> (Query<T>, Frag) {
        if cols.is_empty() {
            return (self, Frag::new("(0 + 0) DESC NULLS LAST"));
        }
        let hits: Vec<Frag> = cols
            .iter()
            .map(|c| Frag::search_hit(c.clone(), text))
            .collect();
        let any = Frag::join(" OR ", hits.clone());
        let rank = Frag::join(" + ", hits);
        let cond = Frag::fill("({0})", &[any]);
        let rank = Frag::fill("({0})", &[rank]);
        (self.where_(cond), Frag::order_term(rank, true))
    }

    /// Set `LIMIT` and `OFFSET`, replacing any the query had.
    pub fn page(mut self, limit: i64, offset: i64) -> Query<T> {
        self.limit = Some(limit);
        self.offset = Some(offset);
        self
    }

    /// `SELECT COUNT(*)` over the query without its order, limit or offset.
    pub fn try_total(&self) -> Result<i64, String> {
        let mut q = self.clone();
        q.orders.clear();
        q.limit = None;
        q.offset = None;
        q.try_count()
    }

    /// See [`Query::try_total`]; traps on error.
    pub fn total(&self, loc: &Loc) -> i64 {
        or_trap(self.try_total(), loc)
    }

    /// Set `LIMIT`; traps if negative.
    pub fn limit(self, n: i64, loc: &Loc) -> Query<T> {
        or_trap(self.try_limit(n), loc)
    }

    /// See [`Query::limit`].
    pub fn try_limit(mut self, n: i64) -> Result<Query<T>, String> {
        self.limit = Some(check_nonneg("limit", n)?);
        Ok(self)
    }

    /// Set `OFFSET`; traps if negative.
    pub fn offset(self, n: i64, loc: &Loc) -> Query<T> {
        or_trap(self.try_offset(n), loc)
    }

    /// See [`Query::offset`].
    pub fn try_offset(mut self, n: i64) -> Result<Query<T>, String> {
        self.offset = Some(check_nonneg("offset", n)?);
        Ok(self)
    }

    /// Return one column expression instead of the model.
    pub fn select<U>(self, column: Frag) -> Query<U> {
        Query {
            session: self.session,
            table: self.table,
            columns: self.columns,
            joins: self.joins,
            loads: Loads::default(),
            wheres: self.wheres,
            orders: self.orders,
            limit: self.limit,
            offset: self.offset,
            selected: Some(column),
            _row: PhantomData,
        }
    }

    /// The selected column, or the model's columns, plus (when
    /// `with_loads`) the loaded tables' columns.
    fn select_list(&self, with_loads: bool) -> Frag {
        match &self.selected {
            Some(f) => f.clone(),
            None => {
                let mut cols: Vec<String> = self
                    .columns
                    .iter()
                    .map(|c| format!("{}.{c}", self.table))
                    .collect();
                if with_loads {
                    self.loads.select_columns(&mut cols);
                }
                Frag::new(&cols.join(", "))
            }
        }
    }

    /// `SELECT <list> FROM ... JOIN ... WHERE ... ORDER BY ... LIMIT ? OFFSET ?`.
    fn render(&self, list: Frag) -> Frag {
        let mut f = Frag::new("SELECT ");
        f.push(list);
        f.sql.push_str(&format!(" FROM {}", self.table));
        for j in &self.joins {
            let kind = if j.left { "LEFT JOIN" } else { "JOIN" };
            f.sql
                .push_str(&format!(" {kind} {} AS {} ON {}", j.table, j.alias, j.on));
        }
        if !self.wheres.is_empty() {
            let parts = self.wheres.iter().map(|w| Frag::paren(w.clone())).collect();
            f.sql.push_str(" WHERE ");
            f.push(Frag::join(" AND ", parts));
        }
        if !self.orders.is_empty() {
            f.sql.push_str(" ORDER BY ");
            f.push(Frag::join(", ", self.orders.clone()));
        }
        match (self.limit, self.offset) {
            (None, None) => {}
            (limit, offset) => {
                f.sql.push_str(" LIMIT ?");
                f.params.push(Value::Int(limit.unwrap_or(-1)));
                if let Some(o) = offset {
                    f.sql.push_str(" OFFSET ?");
                    f.params.push(Value::Int(o));
                }
            }
        }
        f
    }

    /// The query as a subquery: `SELECT <selected column> FROM ...` (the
    /// model's `id` when nothing was selected).
    pub fn subquery(&self) -> Frag {
        let list = self
            .selected
            .clone()
            .unwrap_or_else(|| Frag::new(&format!("{}.id", self.table)));
        self.render(list)
    }

    fn rows(&self, f: &Frag) -> Result<Vec<Vec<Value>>, String> {
        try_query_values(self.session, &f.sql, &f.params)
    }

    /// Run and decode every row.
    pub fn try_all(&self, decode: impl Fn(&mut Row, &Loads) -> T) -> Result<Vec<T>, String> {
        let f = self.render(self.select_list(true));
        let rows = self.rows(&f)?;
        Ok(rows
            .into_iter()
            .map(|r| decode(&mut Row::new(r), &self.loads))
            .collect())
    }

    /// Run and decode the first row (`LIMIT 1` after any offset).
    pub fn try_first(&self, decode: impl Fn(&mut Row, &Loads) -> T) -> Result<Option<T>, String> {
        let mut q = self.clone();
        q.limit = Some(1);
        let f = q.render(q.select_list(true));
        Ok(self
            .rows(&f)?
            .into_iter()
            .next()
            .map(|r| decode(&mut Row::new(r), &self.loads)))
    }

    /// `SELECT COUNT(*) FROM (...)`; respects limit and offset.
    pub fn try_count(&self) -> Result<i64, String> {
        let inner = self.render(self.select_list(false));
        let f = Frag::with(
            &format!("SELECT COUNT(*) FROM ({})", inner.sql),
            inner.params,
        );
        scalar(&self.rows(&f)?)
    }

    /// `SELECT EXISTS(...)`.
    pub fn try_exists(&self) -> Result<bool, String> {
        let inner = self.render(self.select_list(false));
        let f = Frag::with(&format!("SELECT EXISTS({})", inner.sql), inner.params);
        Ok(scalar(&self.rows(&f)?)? != 0)
    }

    /// `UPDATE t SET col = <frag>, ... WHERE id IN (SELECT t.id ...)`;
    /// returns rows changed. `sets` values may use the model's columns
    /// qualified with the table name.
    pub fn try_update(&self, sets: Vec<(&str, Frag)>) -> Result<i64, String> {
        let mut f = Frag::new(&format!("UPDATE {} SET ", self.table));
        let assigns = sets
            .into_iter()
            .map(|(col, v)| Frag::prefix(&format!("{col} ="), v))
            .collect();
        f.push(Frag::join(", ", assigns));
        f.push(self.id_filter());
        try_exec(self.session, &f.sql, &f.params)
    }

    /// `DELETE FROM t WHERE id IN (SELECT t.id ...)`; returns rows deleted.
    pub fn try_delete(&self) -> Result<i64, String> {
        let mut f = Frag::new(&format!("DELETE FROM {}", self.table));
        f.push(self.id_filter());
        try_exec(self.session, &f.sql, &f.params)
    }

    fn id_filter(&self) -> Frag {
        let sub = self.render(Frag::new(&format!("{}.id", self.table)));
        Frag::with(&format!(" WHERE id IN ({})", sub.sql), sub.params)
    }

    /// See [`Query::try_all`]; traps on error.
    pub fn all(&self, decode: impl Fn(&mut Row, &Loads) -> T, loc: &Loc) -> Vec<T> {
        or_trap(self.try_all(decode), loc)
    }

    /// See [`Query::try_first`]; traps on error.
    pub fn first(&self, decode: impl Fn(&mut Row, &Loads) -> T, loc: &Loc) -> Option<T> {
        or_trap(self.try_first(decode), loc)
    }

    /// See [`Query::try_count`]; traps on error.
    pub fn count(&self, loc: &Loc) -> i64 {
        or_trap(self.try_count(), loc)
    }

    /// See [`Query::try_exists`]; traps on error.
    pub fn exists(&self, loc: &Loc) -> bool {
        or_trap(self.try_exists(), loc)
    }

    /// See [`Query::try_update`]; traps on error.
    pub fn update(&self, sets: Vec<(&str, Frag)>, loc: &Loc) -> i64 {
        or_trap(self.try_update(sets), loc)
    }

    /// See [`Query::try_delete`]; traps on error.
    pub fn delete(&self, loc: &Loc) -> i64 {
        or_trap(self.try_delete(), loc)
    }
}

fn scalar(rows: &[Vec<Value>]) -> Result<i64, String> {
    match rows.first().and_then(|r| r.first()) {
        Some(Value::Int(i)) => Ok(*i),
        other => Err(format!("expected one integer, got {other:?}")),
    }
}

/// A query with a function to map over its rows (`q.map(f)`), used by web
/// listings. Never compared or shown for real.
pub struct Mapped<T, F: ?Sized> {
    pub query: Query<T>,
    pub f: Func<F>,
}

impl<T, F: ?Sized> Clone for Mapped<T, F> {
    fn clone(&self) -> Self {
        Mapped {
            query: self.query.clone(),
            f: self.f.clone(),
        }
    }
}

/// Compares the queries only; the functions cannot be compared.
impl<T, F: ?Sized> PartialEq for Mapped<T, F> {
    fn eq(&self, other: &Self) -> bool {
        self.query == other.query
    }
}

impl<T, F: ?Sized> fmt::Debug for Mapped<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<query>")
    }
}

impl<T, F: ?Sized> Show for Mapped<T, F> {
    fn show(&self, out: &mut String) {
        out.push_str("<query>");
    }
}
