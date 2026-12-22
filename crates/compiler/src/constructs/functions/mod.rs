//! Functions: `def`, parameters (defaults and keywords), generics, calls and
//! function values.
//!
//! The header and parameters, the signature and body checks, call-argument
//! matching and type-parameter inference, the Rust functions and calls they
//! become, and their formatting. Lambdas (`fn(x) => ...`) live in `lambdas`.

mod check;
mod codegen;
mod fmt;
pub(crate) mod habits;
mod parse;
#[cfg(test)]
pub(crate) mod tests;
mod type_param;
mod values;
