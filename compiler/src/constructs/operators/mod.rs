//! Operators: arithmetic, comparison, `and`/`or`/`not`, and `None` tests.
//!
//! Precedence parsing of binary and unary expressions, the numeric rules
//! (no `int`/`float` mixing), the `bool` rule for `and`/`or`/`not`, `is None`
//! tests and the narrowing they drive, and the Rust operators they become.
//!
//! Decisions: "Numbers and failure cases" in `docs/decisions.md`.
//! Fixtures: `tests/fixtures/operators/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
