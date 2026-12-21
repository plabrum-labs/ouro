//! Contracts, `module ... implements`, hooks and catalogs.
//!
//! Syntax of `contract` and `module X implements C`, the conformance and
//! hook-call checks, the Rust structs and functions they become, and their
//! formatting.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
mod types;
pub(crate) use types::Bound;
