//! Imports: `import a.b` and `from a.b import x, y`.
//!
//! Parsing the statement and its module path, and formatting it (flat, or
//! parenthesized one name per line). Module loading and the import graph stay
//! in `driver/source/`; name resolution stays in `pipeline/sema/resolve/`.
//!
//! Decisions: "Modules and files" in `docs/decisions.md`.
//! Fixtures: `tests/fixtures/imports/`.

pub(crate) mod fmt;
mod parse;

#[cfg(test)]
mod tests;
