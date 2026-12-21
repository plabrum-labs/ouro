//! Lending functions: `def f(...) -> T lends`, `yield` and `with f(x) as name:`.
//!
//! A lending function sets something up, lends it to the caller with one
//! `yield`, and cleans up afterwards. `with` runs a block while the value is
//! lent.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
pub(crate) mod tests;
