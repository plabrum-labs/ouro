//! Lists, tuples, comprehensions and list methods.
//!
//! Syntax of `[a, b]`, `(a, b)` and `[x for x in xs if p]`, indexing, typing
//! them, the list methods (`map`, `filter`, `fold`, ...), and the Rust
//! `Vec`s, tuples and iterator chains they become.
//!
//! Decisions: the "Lists and tuples" section of `docs/decisions.md`.
//! Fixtures: `tests/fixtures/lists/`.

mod check;
mod codegen;
mod fmt;
mod parse;
#[cfg(test)]
mod tests;
