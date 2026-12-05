//! Control flow: `if`/`elif`/`else`, `return`, and bindings.
//!
//! Syntax of `if` chains, `return`, `let`, assignment and `x: T = e`, the
//! `bool` rule for conditions, and the Rust `return`s (and tail-call jumps)
//! they become.
//!
//! Decisions: no dedicated section in `docs/decisions.md`; see "Paradigm".
//! Fixtures: `tests/fixtures/control/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
