//! Operators: arithmetic, comparison, `and`/`or`/`not`, and `None` tests.
//!
//! Precedence parsing of binary and unary expressions, the numeric rules
//! (no `int`/`float` mixing), the `bool` rule for `and`/`or`/`not`, `is None`
//! tests and the narrowing they drive, and the Rust operators they become.

mod check;
mod codegen;
mod convert;
mod fmt;
mod ops;
mod parse;

pub use ops::{BinOp, UnaryOp};
#[cfg(test)]
mod tests;
