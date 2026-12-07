//! Dependencies: the `dependency` form from the `deps` library
//! (`from legacy_deps import dependency`), with `Scope` and `Dependency`.
//!
//! A dependency is a form whose parameters are its own dependencies and whose
//! return type is what it provides. See "Dependencies" in `docs/decisions.md`
//! and `docs/serve.md`, and JC-042 onward in `docs/judgment-calls.md`.
//! Fixtures are in `tests/fixtures/deps/`.
//!
//! App-scoped dependencies, lending ones included, are created once when `serve`
//! starts and cleaned up in reverse when it shuts down (`constructs/web/serve.rs`);
//! a lending one reached only through `handle` traps. JC-067 to JC-076.
//!
//! - `parse.rs`: the form's syntax. `check.rs`: declaration rules.
//! - `layers.rs`: Router, group and member lists. `resolve.rs`: duplicates,
//!   missing, loops, scope rules, and the creation plan per (site, member).
//! - `codegen.rs`: lowering. `lsp.rs`: hover.

use crate::pipeline::ast::Decl;

pub(crate) mod check;
pub(crate) mod codegen;
pub(crate) mod layers;
pub(crate) mod lsp;
mod parse;
mod resolve;
#[cfg(test)]
mod tests;

pub use layers::{DepInfo, DepList, RouterSite};

/// The form word `deps` exports.
pub const DEPENDENCY_WORD: &str = "dependency";

/// Whether `decl` is a `dependency` declaration.
pub fn is_dependency(decl: &Decl) -> bool {
    decl.form
        .as_ref()
        .is_some_and(|f| f.word.name == DEPENDENCY_WORD && f.path.parts.len() == 1)
}
