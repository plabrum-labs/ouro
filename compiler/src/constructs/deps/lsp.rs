//! Hover for dependencies: the `dependency` word, a dependency's name and
//! `scope=` setting, and which dependency provides a form's dependency
//! parameter.

use crate::driver::span::Span;
use crate::lsp::nav::Found;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::Analysis;

use super::check::{scope_of, DepScope};
use super::is_dependency;

/// Every valid `dependency` declaration.
fn declarations(a: &Analysis) -> impl Iterator<Item = (FuncId, &Decl, &FormHead)> {
    let res = &a.typed.res;
    (0..res.func_locs.len()).filter_map(move |i| {
        let f = FuncId(i as u32);
        let decl = res.func_decl(&a.module, f);
        let form = decl.form.as_ref()?;
        let known = is_dependency(decl)
            && res.scopes[res.func_module(f)]
                .forms
                .contains(&form.word.name);
        known.then_some((f, decl, form))
    })
}

/// The spans this module describes: the `dependency` word and `scope=`.
pub fn names(a: &Analysis) -> Vec<Span> {
    let mut out = Vec::new();
    for (_, decl, form) in declarations(a) {
        out.push(form.word.span);
        out.extend(
            decl.params
                .iter()
                .flatten()
                .filter(|p| p.default.is_some())
                .map(|p| p.name.span),
        );
    }
    out
}

/// What the `dependency` word or `scope` setting at `span` is.
pub fn describe(a: &Analysis, span: Span) -> Option<Found> {
    for (_, decl, form) in declarations(a) {
        if span == form.word.span {
            let module = a
                .typed
                .res
                .modules
                .iter()
                .find(|m| m.library && m.name == "legacy_deps");
            return Some(Found {
                span,
                hover: Some(format!("form dependency (from deps)\n\n{WORD_DOC}")),
                definition: module.map(|m| Span::point(m.file, 0)),
            });
        }
        let setting = decl
            .params
            .iter()
            .flatten()
            .find(|p| p.default.is_some() && p.name.span == span);
        if setting.is_some() {
            return Some(Found {
                span,
                hover: Some(format!("scope: Scope\n\n{SCOPE_DOC}")),
                definition: Some(span),
            });
        }
    }
    None
}

const WORD_DOC: &str = "Provides a value to endpoints that ask for its type, created for each request or once for the app. Listed in `dependencies=[...]` on a Router, group or member.";

const SCOPE_DOC: &str = "`Scope.Request` (the default) creates the value for each request. `Scope.App` creates it once, when `serve` starts, and cleans it up when `serve` shuts down.";

/// Hover for the dependency `f`: what it needs, what it provides, its scope,
/// whether it lends, and its docstring.
pub fn hover(a: &Analysis, f: FuncId) -> Option<String> {
    let decl = a.typed.res.func_decl(&a.module, f);
    if !is_dependency(decl) {
        return None;
    }
    let sig = a.typed.sigs[f.0 as usize].as_ref()?;
    let scope = match scope_of(decl) {
        Some(DepScope::App) => "app",
        _ => "request",
    };
    let params: Vec<String> = sig
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.ty))
        .collect();
    let mut head = format!("dependency {}({})", decl.name.name, params.join(", "));
    head.push_str(&format!(" -> {}", sig.ret));
    if sig.lends {
        head.push_str(" lends");
    }
    if !sig.raises.is_empty() {
        let names: Vec<String> = sig.raises.iter().map(ToString::to_string).collect();
        head.push_str(&format!(" raises {}", names.join(" | ")));
    }
    let mut out = format!("{head}\n\nProvides `{}`; {scope} scope.", sig.ret);
    if sig.lends {
        out.push_str(" Its cleanup runs when the request ends, after the endpoint.");
    }
    if let Some(doc) = &decl.doc {
        let text = doc.text.trim();
        if !text.is_empty() {
            out.push_str(&format!("\n\n{text}"));
        }
    }
    Some(out)
}

/// One line per dependency parameter of member `f`: where its value comes
/// from, by the first Router call that serves the member. A dependency of
/// another module is written with its module (`legacy_orm.session`).
pub fn parameter_notes(a: &Analysis, f: FuncId, decl: &Decl) -> Vec<String> {
    let Some(sig) = a.typed.sigs[f.0 as usize].as_ref() else {
        return Vec::new();
    };
    let Some(plan) =
        (0..a.typed.deps.sites.len().max(1)).find_map(|s| a.typed.deps.plans.get(&(s, f)))
    else {
        return Vec::new();
    };
    let own = a.typed.res.func_module(f);
    decl.params
        .iter()
        .flatten()
        .filter(|p| p.default.is_none())
        .zip(&sig.params)
        .filter_map(|(p, s)| {
            if p.ty.is_none() || a.typed.is_json(&s.ty) {
                return None;
            }
            let provider = plan.iter().copied().find(|&d| {
                a.typed.sigs[d.0 as usize]
                    .as_ref()
                    .is_some_and(|q| q.ret == s.ty)
            })?;
            let name = &a.typed.res.func_decl(&a.module, provider).name.name;
            let m = a.typed.res.func_module(provider);
            let qualified = if m == own {
                name.clone()
            } else {
                format!("{}.{name}", a.typed.res.modules[m].name)
            };
            Some(format!(
                "`{}` comes from the dependency `{qualified}`.",
                p.name.name
            ))
        })
        .collect()
}
