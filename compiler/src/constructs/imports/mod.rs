//! Imports: `import a.b` and `from a.b import x, y`.
//!
//! Parsing the statement and its module path, and formatting it (flat, or
//! parenthesized one name per line). Module loading and the import graph stay
//! in `driver/source/`; name resolution stays in `pipeline/sema/resolve/`.

pub(crate) mod fmt;
mod lines;
mod parse;

pub use lines::{Ident, Import, ImportKind, ModPath};

#[cfg(test)]
mod tests;
