//! Type aliases: `type X = ...`, another name for a type.
//!
//! Parsing the declaration, and expanding an alias on first use (with a
//! check for aliases that refer to themselves).

mod check;
mod parse;
#[cfg(test)]
mod tests;
