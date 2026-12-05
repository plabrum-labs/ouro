//! `match` statements and patterns.
//!
//! Syntax of `match x:` with its `case` arms, guards and patterns (literals,
//! names, constructors, tuples, lists, `|`, `as`), checking and binding them
//! against the subject's type, and the labeled-block Rust they become.
//! Exhaustiveness analysis stays in `pipeline/sema/exhaust.rs`.
//!
//! Decisions: the "Enums, ADTs, and patterns" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/matching/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
