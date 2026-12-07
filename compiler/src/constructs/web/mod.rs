//! Web forms: `group`, `detail`, `listing` and `action` declarations from the
//! shipped `web` library, such as `action posts.delete(post, available=...) -> None:`.
//!
//! The syntax is one generic form declaration (`DeclHead::Form`): a head word,
//! a dotted name, parameters (untyped, typed, or settings with a default), an
//! optional return type and `raises` list, and an optional body. The parser
//! doesn't decide whether the word is a real form; resolve does.
//!
//! A form parameter whose type doesn't implement `Json` is a dependency, not
//! decoded: `constructs/deps/` resolves it from the `dependencies=` lists of the
//! Router, group and member, and codegen creates it per request with reverse
//! cleanup. A request using `legacy_orm.session` runs in one transaction. A group's
//! `load=` takes dependency parameters, then the id last.
//!
//! A listing may return a query (`session.query(M).map(f)`). `listing.rs`
//! checks the return shapes and `sort=` and `search=` against the model, and
//! `listing_filters.rs` checks `filters=`; `listing_codegen.rs` lowers it to a SQL count,
//! the request's filters, the search filter and rank, ordering and `LIMIT/OFFSET`.
//!
//! `guards=` lists on groups and members are checked here and live in
//! `constructs/guards/` (the "Guards" section of `docs/decisions.md`; fixtures
//! in `tests/fixtures/guards/`).
//!
//! `serve(router, port=)` (`serve.rs`) is a library stub whose body the compiler
//! writes, like `handle`: it creates the Router's app-scoped dependencies once,
//! runs the HTTP server from `runtime/src/server.rs`, and cleans up on Ctrl-C.
//! Tests: `tests/serve/` and `compiler/tests/serve.rs`; plan: `docs/plans/serve-http.md`.
//!
//! Decisions: the "Web forms" section of `docs/decisions.md` (and JC-031 in
//! `docs/judgment-calls.md`). Design: `docs/web-forms.md`, plan: `docs/plans/web-forms.md`.
//! Fixtures: `tests/fixtures/web/`.

pub mod check;
pub(crate) mod codegen;
mod fmt;
mod forms;
pub(crate) mod listing;
mod listing_codegen;
pub(crate) mod listing_filters;
pub mod lsp;
pub use forms::GroupInfo;
pub use listing::ListingSource;
mod parse;
mod serve;
#[cfg(test)]
mod tests;
