//! Web forms: `group`, `detail`, `listing` and `action` declarations from the
//! shipped `web` library, such as `action posts.delete(post, available=...) -> None:`.
//!
//! The syntax is one generic form declaration (`DeclHead::Form`): a head word,
//! a dotted name, parameters (untyped, typed, or settings with a default), an
//! optional return type and `raises` list, and an optional body. The parser
//! doesn't decide whether the word is a real form; resolve does.
//!
//! A form parameter typed `orm.Session` is the request's session (not decoded);
//! `Router(database=...)` supplies the database, and a request that uses a
//! session runs in one transaction (commit below status 400, else roll back).
//! A group's `load=` may take `(session, id)`.
//!
//! Decisions: the "Web forms" section of `docs/decisions.md` (and JC-031 in
//! `docs/judgment-calls.md`). Design: `docs/web-forms.md`, plan: `docs/plans/web-forms.md`.
//! Fixtures: `tests/fixtures/web/`.

pub mod check;
mod codegen;
mod fmt;
mod forms;
pub mod lsp;
pub use forms::GroupInfo;
mod parse;
#[cfg(test)]
mod tests;
