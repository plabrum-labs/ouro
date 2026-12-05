//! Lambdas and closures (`fn(x) => ...`).
//!
//! Syntax of `fn(x, y: T) -> R => body`, typing it from the expected
//! function type, inferring what it raises, and the Rust closure it becomes.
//!
//! Decisions: the "Functions as values" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/lambdas/`.

mod check;
mod codegen;
mod parse;
#[cfg(test)]
mod tests;
