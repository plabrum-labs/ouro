//! Guards: functions listed in `guards=` on a Router, a group or a member.
//! A guard is a top-level `def` that returns `None`, has every parameter typed
//! and no defaults, and may raise errors that are `Json` and have a `status`.
//! Its name in a `guards=` list has the type `web.Guard`.
//!
//! - `check.rs`: the literal list and the rules for a guard.
//! - `errors.rs`: each endpoint's error list.
//! - `lsp.rs`: hover for `guards=`, guard parameters, the chain and errors.
//! - `codegen.rs`: `Guard(_id=..)` values, and running the chain in a handler.
//!
//! Decisions: the "Guards" section of `docs/decisions.md` (JC-058 onward in
//! `docs/judgment-calls.md`). Design: `docs/serve.md`.
//! Fixtures are in `tests/fixtures/guards/`.

pub(crate) mod check;
pub(crate) mod codegen;
pub(crate) mod errors;
pub(crate) mod lsp;
#[cfg(test)]
mod tests;
