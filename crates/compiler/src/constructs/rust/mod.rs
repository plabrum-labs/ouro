//! `rust.Name[T, ...]` types: Rust types from `crates/runtime/src/rust.rs`, usable only in
//! shipped library modules.

mod check;
mod codegen;
pub(crate) mod lsp;
mod parse;
#[cfg(test)]
mod tests;

use crate::pipeline::sema::types::Type;

/// Every name `crates/runtime/src/rust.rs` exports, with its number of type parameters.
pub(crate) const NAMES: &[(&str, usize)] = &[
    ("i64", 0),
    ("f64", 0),
    ("bool", 0),
    ("String", 0),
    ("Vec", 1),
    ("Iter", 1),
    ("Connection", 0),
    ("Session", 0),
    ("Row", 0),
    ("Value", 0),
    ("AppScope", 0),
];

pub(crate) const PREFIX: &str = "rust.";

/// Whether `==` works on the Rust type `name`; not `f64`, where `nan != nan`.
pub(crate) fn is_eq(name: &str) -> bool {
    matches!(name, "i64" | "bool" | "String")
}

/// Whether `<` works on the Rust type `name`.
pub(crate) fn is_ord(name: &str) -> bool {
    matches!(name, "i64" | "f64" | "String")
}

/// Whether the runtime can print the Rust type `name`.
pub(crate) fn is_printable(name: &str) -> bool {
    matches!(name, "i64" | "f64" | "bool" | "String")
}

pub(crate) fn arity(name: &str) -> Option<usize> {
    NAMES.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
}

pub(crate) fn rust_type(t: &Type, go: &dyn Fn(&Type) -> String) -> String {
    let Type::Rust(name, args) = t else {
        unreachable!("not a rust type: {t}")
    };
    if matches!(&**name, "i64" | "f64" | "bool") {
        return name.to_string();
    }
    if args.is_empty() {
        return format!("::ouro_rt::rust::{name}");
    }
    let args: Vec<String> = args.iter().map(go).collect();
    format!("::ouro_rt::rust::{name}<{}>", args.join(", "))
}
