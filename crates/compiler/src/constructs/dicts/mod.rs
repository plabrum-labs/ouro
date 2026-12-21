//! `dict[K, V]`: literals `{k: v}` and comprehensions, and the key `Eq` check.
//! The rest (`d[k]`, `in`, `len`, `d | e`, the methods) is Ouro in `core`'s
//! `record dict`; `habits.rs` has the errors that say what to write instead
//! of a Python habit. A dict is an immutable, insertion-ordered
//! `ouro_rt::Dict`.

mod check;
pub(crate) use check::pair_parts;
mod codegen;
mod fmt;
pub(crate) mod habits;
mod parse;
#[cfg(test)]
mod tests;
