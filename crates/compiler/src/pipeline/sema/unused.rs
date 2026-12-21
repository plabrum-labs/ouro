//! Warnings for unused local bindings and unused top-level functions.
//!
//! - A local binding (`x = e`, `x: T = e`, including ones inside branches,
//!   and the `x` of a comprehension's `for x in xs`) that is never used
//!   warns at its name. `for _ in xs` binds nothing.
//! - A top-level function that is never referenced from another function
//!   warns at its name. A function that only calls itself is still unused.
//!   `main` is exempt. A file without `main` is a library module, whose
//!   functions are for other files to call, so it gets no function
//!   warnings.
//! - Parameters are never warned about.
//! - Names starting with `_` are exempt.
//!
//! Parser recovery can drop code, and with it the only use of a name, so
//! these warnings stay quiet where a syntax error could be the cause:
//! local warnings are skipped in a function that contains a syntax error,
//! and function warnings in a file that contains one. Likewise an unknown
//! name is often a misspelled use of a local (`subtotl` for `subtotal`), so
//! a function with an unknown name gets no local warnings either.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::resolve::{FuncId, Item, LocalKind, Res, Resolution};
use crate::pipeline::tree::{Kind, Node};

const NOTE: &str = "prefix it with `_` if this is intentional";

pub fn unused(tree: &[Node], res: &Resolution, syntax_errors: &[Span]) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let contains = |outer: Span, inner: Span| {
        outer.file == inner.file && outer.start <= inner.start && inner.start <= outer.end
    };
    let funcs = res.func_locs.len();
    let damaged: Vec<bool> = (0..funcs)
        .map(|f| res.func_parts(tree, FuncId(f as u32)))
        .map(|d| {
            syntax_errors
                .iter()
                .chain(&res.unknown)
                .any(|&e| contains(d.span(), e))
        })
        .collect();

    let mut local_used = vec![false; res.locals.len()];
    // Whether each function is referenced from outside its own body.
    let mut func_used = vec![false; funcs];
    for (&span, &r) in &res.uses {
        match r {
            Res::Local(id) => local_used[id.0 as usize] = true,
            Res::Func(FuncId(f)) | Res::Value(FuncId(f)) => {
                let own = res.func_parts(tree, FuncId(f));
                if !contains(own.span(), span) {
                    func_used[f as usize] = true;
                }
            }
            Res::Builtin(_) | Res::Type(_) | Res::Ctor(..) => {}
        }
    }

    for (i, local) in res.locals.iter().enumerate() {
        if local.kind == LocalKind::Param
            || local_used[i]
            || local.name.starts_with('_')
            || damaged.get(local.func.0 as usize).copied().unwrap_or(false)
        {
            continue;
        }
        diags.push(
            Diagnostic::warning(
                local.span,
                format!(
                    "`{}` is never used",
                    crate::constructs::macros::written_name(&local.name, local.span)
                ),
            )
            .with_note(NOTE),
        );
    }

    if syntax_errors.is_empty() && res.main_func().is_some() {
        for (i, &used) in func_used.iter().enumerate() {
            let id = FuncId(i as u32);
            // Methods and properties are reached through values; only
            // top-level functions are reported.
            if !res.is_top_level(id) {
                continue;
            }
            let decl = res.func_parts(tree, id);
            let name = decl.name().text();
            // Only the first of duplicate definitions is resolvable.
            let m = res.func_module(id);
            let is_first = res.scopes[m].own.get(name) == Some(&Item::Func(id));
            // A public function of another module is for others to use.
            let library = Some(m) != res.entry && decl.private().is_none();
            let is_macro =
                decl.kind() == Kind::Macro || res.expansions.contains_key(&decl.name().span());
            let stub = decl.stub().is_some();
            if used
                || name == "main"
                || name.starts_with('_')
                || !is_first
                || library
                || is_macro
                || stub
            {
                continue;
            }
            diags.push(
                Diagnostic::warning(
                    decl.name().span(),
                    format!("function `{name}` is never called"),
                )
                .with_note(NOTE),
            );
        }
    }
    diags
}

#[cfg(test)]
mod tests;
