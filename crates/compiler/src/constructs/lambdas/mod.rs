//! Lambdas and closures (`fn(x) => ...`).
//!
//! Syntax of `fn(x, y: T) -> R => body`, typing it from the expected
//! function type, inferring what it raises, and the Rust closure it becomes.

mod check;
mod codegen;
mod parse;
#[cfg(test)]
mod tests;
