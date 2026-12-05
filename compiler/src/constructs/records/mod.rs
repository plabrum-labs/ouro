//! Records, and records that wrap a single value (`record X(base)`).
//!
//! Syntax of the header and body, field and constructor checks, `replace`,
//! the Rust structs they become, and their formatting.
//!
//! Decisions: the "Records" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/records/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
