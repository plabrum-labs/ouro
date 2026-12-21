//! Lists, tuples and comprehensions.
//!
//! Syntax of `[a, b]`, `(a, b)` and `[x for x in xs if p]`, indexing, typing
//! them, and the Rust lists, tuples and iterator chains they become. The list
//! methods are Ouro in `core`'s `record list`; `habits.rs` has the errors that
//! say what to write instead of a Python habit.

mod check;
mod codegen;
mod fmt;
pub(crate) mod habits;
mod parse;
#[cfg(test)]
mod tests;
