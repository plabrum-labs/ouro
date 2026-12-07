//! `rust.Name[T, ...]` types: Rust types from `runtime/src/rust.rs`, usable only in
//! shipped library modules. See "The Rust escape hatch" in `docs/decisions.md`.
//! Fixtures are in `tests/fixtures/rust/`.

mod check;
mod codegen;
pub(crate) mod lsp;
mod parse;
#[cfg(test)]
mod tests;

use crate::pipeline::sema::types::Type;

/// Every name `runtime/src/rust.rs` exports, with its number of type parameters.
pub(crate) const NAMES: &[(&str, usize)] = &[
    ("i64", 0),
    ("f64", 0),
    ("bool", 0),
    ("String", 0),
    ("Vec", 1),
    ("Connection", 0),
    ("Session", 0),
    ("Row", 0),
    ("Value", 0),
    ("AppScope", 0),
];

pub(crate) const PREFIX: &str = "rust.";

pub(crate) use check::takes_loc;

pub(crate) fn arity(name: &str) -> Option<usize> {
    NAMES.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
}

pub(crate) fn rust_type(t: &Type, go: &dyn Fn(&Type) -> String) -> String {
    let Type::Rust(name, args) = t else {
        unreachable!("not a rust type: {t}")
    };
    if args.is_empty() {
        return format!("::ouro_rt::rust::{name}");
    }
    let args: Vec<String> = args.iter().map(go).collect();
    format!("::ouro_rt::rust::{name}<{}>", args.join(", "))
}
