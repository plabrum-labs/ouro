//! Functions: `def`, parameters (defaults and keywords), generics, calls and
//! function values.
//!
//! The header and parameters, the signature and body checks, call-argument
//! matching and type-parameter inference, the Rust functions and calls they
//! become, and their formatting. Lambdas (`fn(x) => ...`) live in `lambdas`.
//!
//! Decisions: the "Calls and construction" and "Functions as values" sections
//! of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/functions/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
