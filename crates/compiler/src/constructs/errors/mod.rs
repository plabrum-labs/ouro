//! Errors: `raises` clauses, `raise`, `try`/`except`, `except` patterns, the
//! one-line `x = f() except: ...`, and hook raises.
//!
//! Parsing them, checking that every error is raised, handled or declared,
//! and the `Result`-style Rust they become. `raises.rs` infers and propagates
//! `raises` clauses; `check.rs` checks `raise` and `try`/`except`.

mod check;
mod codegen;
mod fmt;
mod parse;
pub(crate) mod raises;
#[cfg(test)]
mod tests;
