//! ORM models: `model User(table="users"):` with a body of record fields, from
//! the `orm` library (`from orm import model`).
//!
//! The syntax is a form declaration (`DeclHead::Form`, see `constructs/web`)
//! whose head word is `model`. The settings (`table="users"`) are the form's
//! parameters; the body is read like a record body, so the fields are in
//! `Decl::members` and `Decl::body` is `None`.
//!
//! Queries: `session.query(Model)` returns a `Query[T]` whose conditions are
//! compiled to SQL. `columns` types column references (`Model.field`, through
//! relationships, `.desc`), `query` checks the building and running methods,
//! `sql` is the one walk over a condition used for errors and output,
//! `query_codegen` lowers queries to Rust, and `lsp_query` holds the hover and
//! go-to-definition cases.
//!
//! Decisions: the "ORM models and writes" and "ORM queries" sections of
//! `docs/decisions.md` (and JC-035, JC-036 in `docs/judgment-calls.md`).
//! Design: `docs/orm.md`, plans: `docs/plans/orm-models.md`,
//! `docs/plans/orm-queries.md`. Fixtures: `tests/fixtures/orm/` (`query_*`
//! for queries).

pub mod check;
pub(crate) mod codegen;
pub(crate) mod columns;
mod fmt;
pub(crate) mod lsp;
mod lsp_query;
pub mod model;
mod parse;
pub(crate) mod query;
mod query_codegen;
pub mod resolve;
pub mod session;
pub mod sql;

/// The head word that makes a form declaration a model.
pub const MODEL_WORD: &str = "model";
