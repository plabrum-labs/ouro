//! The stages a program passes through, from source text to generated Rust.

/// The checked syntax tree to a Rust program.
pub mod codegen;
/// The source formatter.
pub mod fmt;
/// Tokens, indentation, numbers, strings.
pub mod lexer;
/// Turns tokens into the syntax tree.
pub mod parser;
/// Name resolution, type checking, and the other semantic passes.
pub mod sema;
/// Reading the syntax tree through its views.
pub mod tree;
