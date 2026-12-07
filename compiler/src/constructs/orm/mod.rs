//! ORM models: `model User(table="users"):` with a body of record fields, from
//! the `orm` library (`from legacy_orm import model`).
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
//! `q.map(f)` gives a hidden `MappedQuery[T, U]` with no methods; only a web
//! listing uses it (see `constructs/web/listing.rs`).
//!
//! Relationship loading: `.load(Post.author)` joins the related table and
//! fills `post.author`. `loads` is the analysis that reports reading a
//! relationship that isn't loaded within one function, `load_state` holds its
//! value states, and `loads_summary` runs it over all functions to a fixed
//! point and checks calls.
//!
//! Decisions: the "ORM models and writes", "ORM queries" and "ORM relationship
//! loading" sections of `docs/decisions.md` (and JC-035, JC-036, JC-037 in
//! `docs/judgment-calls.md`).
//! Design: `docs/orm.md`, plans: `docs/plans/orm-models.md`,
//! `docs/plans/orm-queries.md`. Fixtures: `tests/fixtures/orm/` (`query_*`
//! for queries).

pub mod check;
pub(crate) mod codegen;
pub(crate) mod columns;
mod fmt;
pub mod load_state;
pub mod loads;
pub mod loads_summary;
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
