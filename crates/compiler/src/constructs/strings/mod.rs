//! Strings: `str`, string literals and their quoting, f-strings and format specs.
//!
//! Parsing an f-string's embedded expressions, the format-spec rules (which
//! spec parts apply to which type), the Rust that builds an f-string, and the
//! formatter's quote normalization. Lexing strings stays in
//! `pipeline/lexer/strings.rs`.

mod check;
pub(crate) mod codegen;
pub(crate) mod fmt;
pub(crate) mod habits;
mod parse;
mod spec;

pub use spec::{Align, FormatSpec};
#[cfg(test)]
mod tests;
