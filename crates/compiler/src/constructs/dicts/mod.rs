//! `dict[K, V]`: literals `{k: v}`, comprehensions, `d[k]`, `in`, `len`, and
//! the methods `get`, `set`, `without`, `keys`, `values`, `items`, and `d | e`.
//! A dict is an immutable, insertion-ordered `ouro_rt::Dict`.

mod check;
pub(crate) use check::pair_parts;
mod codegen;
mod fmt;
pub(crate) mod lsp;
mod parse;
#[cfg(test)]
mod tests;
