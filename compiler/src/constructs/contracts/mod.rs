//! Contracts, `module ... implements`, hooks and catalogs.
//!
//! Syntax of `contract`, `module X implements C` and `posting`, the
//! conformance and hook-call checks, the Rust structs and functions they
//! become, and their formatting.
//!
//! Decisions: the "Contracts and implementations" section of
//! `docs/decisions.md`. Fixtures: `tests/fixtures/contracts/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
mod types;
