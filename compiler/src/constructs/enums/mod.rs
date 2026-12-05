//! Enums: declarations with payload cases, and constructing a case.
//!
//! Syntax of the header and cases, the case and `Eq` checks, the Rust enums
//! they become, and their formatting. `match` on an enum lives in `matching`.
//!
//! Decisions: the "Enums, ADTs, and patterns" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/enums/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
