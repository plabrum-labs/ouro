//! The stages a program passes through, from source text to generated Rust.

/// Declarations, statements, expressions, patterns, types.
pub mod ast;
/// The checked AST to a Rust program.
pub mod codegen;
/// The source formatter.
pub mod fmt;
/// Tokens, indentation, numbers, strings.
pub mod lexer;
/// Turns tokens into the AST.
pub mod parser;
/// Name resolution, type checking, and the other semantic passes.
pub mod sema;
/// Reading the syntax tree through its views.
pub mod tree;
