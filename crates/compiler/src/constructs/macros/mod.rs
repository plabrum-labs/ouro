//! Macros: `macro` declarations, `quote:` with `{x}` and `{..xs}` holes,
//! the expand stage that runs them, compile-time lists (`collected()`), and
//! default hooks of contracts for types copied into each record, and
//! `contract C(derive=m)`, which calls `m` for each type that implements `C`.

pub(crate) mod boundary;
pub(crate) mod check;
mod codegen;
mod collect;
mod derive;
mod expand;
mod expr_use;
mod fmt;
pub mod kinds;
pub(crate) mod lsp;
mod parse;
pub(crate) mod resolve;
pub(crate) mod run;
pub mod unroll;
mod use_parse;

pub use boundary::Expansion;
pub use expand::expand;

/// Drop errors in derived code while the program has an error of its own:
/// they follow from it, as `check` failing makes the derive's `try` wrong.
pub fn drop_derived_cascades(
    diags: &mut Vec<crate::driver::diag::Diagnostic>,
    expansions: &std::collections::HashMap<crate::driver::span::Span, Expansion>,
) {
    let derived = |d: &crate::driver::diag::Diagnostic| {
        expansions.get(&d.span).is_some_and(|x| x.at_use.is_some())
    };
    if diags.iter().any(|d| d.is_error() && !derived(d)) {
        diags.retain(|d| !derived(d));
    }
}

/// Move each error inside `Syntax.blame(expr, at=node, note=...)` to `node`,
/// with the note as its label, dropping labels into generated code; the several errors one `expr` makes become one.
pub fn blame_diagnostics(
    diags: &mut Vec<crate::driver::diag::Diagnostic>,
    expansions: &std::collections::HashMap<crate::driver::span::Span, Expansion>,
) {
    let mut seen = std::collections::HashSet::new();
    let moved = std::mem::take(diags);
    for mut d in moved {
        let blame = expansions.get(&d.span).and_then(|x| x.blame.as_ref());
        if let Some((at, note)) = blame {
            d.span = *at;
            d.primary_label = Some(note.clone());
            d.labels.clear();
        }
        if blame.is_none() || seen.insert((d.span, d.message.clone())) {
            diags.push(d);
        }
    }
}

/// Connect each error in code a macro made with the other end: the use,
/// or the macro code.
pub fn label_expansions(
    diags: &mut [crate::driver::diag::Diagnostic],
    expansions: &std::collections::HashMap<crate::driver::span::Span, Expansion>,
) {
    for d in diags {
        // A name the macro took from its use is defined there, not in the macro.
        for label in &mut d.labels {
            if let Some(at) = expansions.get(&label.span).and_then(|x| x.at_use) {
                label.span = at;
            }
        }
        let Some(x) = expansions.get(&d.span) else {
            continue;
        };
        if let Some(at) = x.at_use {
            *d = d
                .clone()
                .with_label(at, format!("in this use of macro `{}`", x.macro_name));
            continue;
        }
        let Some(code) = x.code else {
            continue;
        };
        let from = if x.contract {
            format!("from the default in `{}`", x.macro_name)
        } else {
            format!("from macro `{}`", x.macro_name)
        };
        *d = if code.file == crate::driver::source::CORE_FILE {
            d.clone().with_note(format!("{from}, in `core`"))
        } else {
            d.clone().with_label(code, from)
        };
    }
}

/// A name as it was written: hygiene renamed `x` in a quote to `x__3`.
/// Only names macros made (`span` has a mark) were renamed.
pub fn written_name(name: &str, span: crate::driver::span::Span) -> &str {
    if span.mark == 0 {
        return name;
    }
    match name.rsplit_once("__") {
        Some((base, n))
            if !base.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => name,
    }
}

pub(crate) fn macros_in(
    program: &crate::driver::source::Program,
    typed: &crate::pipeline::sema::Typed,
    m: usize,
) -> Vec<(String, crate::pipeline::sema::resolve::FuncId)> {
    let range = program.modules[m].decls.clone();
    (0..typed.res.func_locs.len())
        .filter_map(|f| {
            let loc = typed.res.func_locs[f];
            let d = &program.tree[loc.decl];
            let own = range.contains(&loc.decl) && loc.member.is_none();
            (own && d.kind == ouro_syntax::Kind::Macro).then(|| {
                (
                    expand::name_of(d).to_string(),
                    crate::pipeline::sema::resolve::FuncId(f as u32),
                )
            })
        })
        .collect()
}

/// The Rust of the macros in shipped modules, for `crates/builtins/src/generated.rs`.
pub fn builtins_rust() -> Result<String, String> {
    use crate::driver::diag::{render_all, Diagnostic};
    let entry = std::path::PathBuf::from("<builtins>/main.ouro");
    let imports: String = crate::driver::source::library::macro_modules()
        .iter()
        .map(|n| format!("import {n}\n"))
        .collect();
    let spec = crate::ProjectSpec::of_file(&entry);
    let read = |p: &std::path::Path| {
        if p == entry {
            Ok(imports.clone())
        } else {
            Err(format!("no file `{}`", p.display()))
        }
    };
    let mut map = crate::driver::span::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    if a.diagnostics.iter().any(Diagnostic::is_error) {
        return Err(render_all(&a.diagnostics, &map));
    }
    let macros: Vec<_> = (0..a.program.modules.len())
        .filter(|&i| a.program.modules[i].library)
        .flat_map(|i| macros_in(&a.program, &a.typed, i))
        .collect();
    let rust = crate::pipeline::codegen::generate_macro_library(
        &a.program.tree,
        &a.typed,
        &map,
        macros,
        true,
    );
    let body: Vec<&str> = rust
        .lines()
        .filter(|l| !l.starts_with("#![") && !l.starts_with("// Generated"))
        .collect();
    Ok(format!(
        "// Generated by `just builtins` from the shipped modules. Do not edit.\n{}\n",
        body.join("\n").trim()
    ))
}

#[cfg(test)]
mod tests;
