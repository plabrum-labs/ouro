//! Records, and records that wrap a single value (`record X(base)`).
//!
//! Syntax of the header and body, field and constructor checks, `replace`,
//! the Rust structs they become, and their formatting. Record and field
//! docstrings (`"""..."""`) are parsed and shown on hover, nothing more.
//!
//! `checked.rs` is the built-in `Checked` contract: the `check` signature, the
//! raise effect of building a checked record, and the generated call to
//! `check`. Its decisions are under "Contracts and implementations" in
//! `docs/decisions.md`. A constructor or wrap built only from constants has
//! its `check` run while compiling (a generated probe program, see
//! `docs/architecture.md`), and doesn't raise.
//!
//! Decisions: the "Records" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/records/`.

mod check;
mod checked;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
