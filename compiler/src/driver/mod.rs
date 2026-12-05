//! What runs the pipeline, and what every stage shares.

/// The generated Cargo project, and running rustc on it.
pub mod build;
/// The commands: run, check, fmt, lsp.
pub mod cli;
/// Diagnostics: the type, rendering, notes and help lines.
pub mod diag;
/// Files, module loading, and the import graph.
pub mod source;
/// Source positions, files and the source map.
pub mod span;
/// Running a stage on a large stack.
pub mod stack;
