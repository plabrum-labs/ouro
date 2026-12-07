//! `implements Json`: a record or enum that gets a generated `encode` and a
//! strict `decode`.
//!
//! So far this is the declaration rules: every field must be `Json`, and a
//! `Json` type can't write its own `encode` or `decode`. Typing the calls,
//! the runtime and code generation follow (see `docs/plans/json.md`).
//!
//! Decisions: the "Contracts" section of `docs/decisions.md` and `docs/json.md`.
//! Fixtures: `tests/fixtures/json/`.

mod check;
mod codegen;
mod decode;
mod encode;
pub mod lsp;
pub(crate) mod names;
#[cfg(test)]
mod tests;
pub(crate) mod value;
