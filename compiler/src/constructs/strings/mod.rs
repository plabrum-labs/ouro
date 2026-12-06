//! Strings: `str`, string literals and their quoting, f-strings and format specs.
//!
//! Parsing an f-string's embedded expressions, the format-spec rules (which
//! spec parts apply to which type), the Rust that builds an f-string, and the
//! formatter's quote normalization. Lexing strings stays in
//! `pipeline/lexer/strings.rs`.
//!
//! Decisions: "Types" in `docs/decisions.md` (no strings-specific section yet).
//! Fixtures: `tests/fixtures/strings/`.

mod check;
pub(crate) mod codegen;
pub(crate) mod fmt;
pub(crate) mod lsp;
mod parse;
#[cfg(test)]
mod tests;
