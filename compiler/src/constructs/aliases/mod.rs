//! Type aliases: `type X = ...`, another name for a type.
//!
//! Parsing the declaration, and expanding an alias on first use (with a
//! check for aliases that refer to themselves).
//!
//! Decisions: the "Aliases and distinct types" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/aliases/`.

mod check;
mod parse;
#[cfg(test)]
mod tests;
