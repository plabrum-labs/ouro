//! The built-in macros (`and`, `or` and `elif` in the `macros` module), compiled from
//! Ouro and linked into the compiler. `generated.rs` is written by
//! `just builtins`; a test fails when it is stale.
#![allow(warnings, clippy::all)]

include!("generated.rs");
