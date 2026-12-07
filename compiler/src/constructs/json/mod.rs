//! `implements Json`: the `Json` contract and its `json_derive` macro live in
//! `json.ouro`. This folder links the built-in types to their library
//! functions, checks wire-name clashes, and keeps the older codegen the web
//! library still uses.
//!
//! Decisions: the "Contracts" section of `docs/decisions.md` and `docs/json.md`.
//! Fixtures: `tests/fixtures/json/`.

mod check;
mod codegen;
mod decode;
mod encode;
mod link;
pub(crate) mod names;
#[cfg(test)]
mod tests;
pub(crate) mod value;
