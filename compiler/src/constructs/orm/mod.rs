//! ORM models: `model User(table="users"):` with a body of record fields, from
//! the `orm` library (`from orm import model`).
//!
//! The syntax is a form declaration (`DeclHead::Form`, see `constructs/web`)
//! whose head word is `model`. The settings (`table="users"`) are the form's
//! parameters; the body is read like a record body, so the fields are in
//! `Decl::members` and `Decl::body` is `None`.
//!
//! Decisions: the "ORM models and writes" section of `docs/decisions.md` (and
//! JC-035 in `docs/judgment-calls.md`). Design: `docs/orm.md`, plan: `docs/plans/orm-models.md`.
//! Fixtures: `tests/fixtures/orm/`.

pub mod check;
pub(crate) mod codegen;
mod fmt;
pub(crate) mod lsp;
pub mod model;
mod parse;
pub mod resolve;
pub mod session;

/// The head word that makes a form declaration a model.
pub const MODEL_WORD: &str = "model";
