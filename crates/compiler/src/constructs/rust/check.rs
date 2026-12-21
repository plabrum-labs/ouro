use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::TypeKind;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::typed::OperatorCall;
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::tree::v;

use super::{arity, NAMES, PREFIX};

impl Checker<'_> {
    pub(crate) fn lower_rust(
        &mut self,
        t: v::TypeExpr,
        name: v::Name,
        args: &[v::TypeExpr],
        quiet: bool,
    ) -> Type {
        let bare = name.text().strip_prefix(PREFIX).unwrap_or(name.text());
        let targs: Vec<Type> = args.iter().map(|&a| self.lower(a, quiet)).collect();
        let Some(n) = arity(bare) else {
            if !quiet {
                let all: Vec<&str> = NAMES.iter().map(|(n, _)| *n).collect();
                self.err(
                    Diagnostic::error(name.span(), format!("unknown Rust type `{}`", name.text()))
                        .with_note(format!("the runtime provides: {}", all.join(", "))),
                );
            }
            return Type::Error;
        };
        let m = self.typed.res.module_of_file(t.span().file);
        if !self.typed.res.modules[m].library {
            if !quiet {
                self.err(
                    Diagnostic::error(
                        t.span(),
                        "`rust.` types are only for shipped library modules",
                    )
                    .with_note("Rust types are not part of the language for programs"),
                );
            }
            return Type::Error;
        }
        if n != targs.len() {
            if !quiet {
                self.err(Diagnostic::error(
                    t.span(),
                    format!(
                        "`{}` takes {n} type argument{}",
                        name.text(),
                        if n == 1 { "" } else { "s" }
                    ),
                ));
            }
            return Type::Error;
        }
        if targs.iter().any(Type::is_error) {
            return Type::Error;
        }
        let ty = Type::Rust(bare.into(), targs);
        if !quiet {
            self.typed.rust_refs.insert(name.span(), ty.clone());
        }
        ty
    }
}

impl Checker<'_> {
    pub(crate) fn in_library(&self, span: Span) -> bool {
        let m = self.typed.res.module_of_file(span.file);
        self.typed.res.modules[m].library
    }

    /// `extern def`: shipped modules only, and a plain function: what the
    /// runtime function does when it fails is its own business, so it can't
    /// lend or raise, except what the functions it is given raise: `raises E`
    /// where `E` is a type parameter in the `raises` of a function parameter.
    pub(crate) fn check_extern(&mut self, id: FuncId, decl: v::DeclParts) {
        let Some(kw) = decl.external().map(|e| e.span()) else {
            return;
        };
        if let Some(span) = decl.lends().map(|l| l.span()) {
            self.err(Diagnostic::error(
                span,
                "an `extern def` can't lend: a runtime function returns its result",
            ));
        }
        if let (Some(r), Some(sig)) = (decl.raises(), self.typed.sigs[id.0 as usize].clone()) {
            let passed: Vec<&Type> = sig
                .params
                .iter()
                .filter_map(|p| match &p.ty {
                    Type::Fn { raises, .. } => Some(raises),
                    _ => None,
                })
                .flatten()
                .collect();
            let fixed = sig
                .raises
                .iter()
                .any(|t| !matches!(t, Type::Param(..)) || !passed.contains(&t));
            if fixed {
                self.err(
                    Diagnostic::error(
                        r.span(),
                        "an `extern def` can raise only what its function parameters raise",
                    )
                    .with_note("write `raises E` where `E` is in the `raises` of a `fn` parameter"),
                );
            }
        }
        if !self.in_library(kw) {
            self.err(
                Diagnostic::error(kw, "`extern def` is only for shipped library modules")
                    .with_note("Rust functions are not part of the language for programs"),
            );
            return;
        }
        if takes_loc(decl.name().text()) {
            self.typed.loc_fns.insert(id);
        }
    }

    pub(crate) fn note_lib_call(&mut self, span: Span, callee: FuncId) {
        if let Some(f) = self.cur_fn {
            if self.in_library(span) {
                self.typed.lib_calls.push((f, callee));
            }
        }
    }

    pub(crate) fn note_hook_call(&mut self, span: Span, contract: DefId, hook: &str) {
        if let Some(f) = self.cur_fn {
            if self.in_library(span) {
                self.typed.hook_calls.push((f, contract, hook.to_string()));
            }
        }
    }

    pub(crate) fn insert_operator(&mut self, span: Span, call: OperatorCall, recv: &Type) {
        if matches!(recv, Type::Param(..)) {
            self.note_hook_call(span, call.contract, call.hook);
        }
        self.typed.operators.insert(span, call);
    }

    fn implemented_hooks(&self) -> Vec<(DefId, String, FuncId)> {
        let typed = &self.typed;
        let mut out = Vec::new();
        for (i, info) in typed.types.iter().enumerate() {
            let id = DefId(i as u32);
            if let TypeKind::Impl(imp) = &info.kind {
                if let Some(c) = imp.contract {
                    out.extend(imp.funcs.iter().map(|(n, f)| (c, n.clone(), *f)));
                }
            }
            for (c, _) in typed.type_impls.get(&id).into_iter().flatten() {
                let Some(ci) = typed.contract(*c) else {
                    continue;
                };
                for h in &ci.hooks {
                    if let Some(f) = typed.member_func(id, &h.name) {
                        out.push((*c, h.name.clone(), f));
                    }
                }
            }
        }
        out
    }

    pub(crate) fn close_loc_fns(&mut self) {
        let implemented = self.implemented_hooks();
        loop {
            let mut grew = false;
            for (c, hook, f) in &implemented {
                if self.typed.loc_fns.contains(f) && self.typed.loc_hooks.insert((*c, hook.clone()))
                {
                    grew = true;
                }
            }
            for (caller, c, hook) in &self.typed.hook_calls {
                if self.typed.loc_hooks.contains(&(*c, hook.clone()))
                    && self.typed.loc_fns.insert(*caller)
                {
                    grew = true;
                }
            }
            for &(caller, callee) in &self.typed.lib_calls {
                if self.typed.loc_fns.contains(&callee) && self.typed.loc_fns.insert(caller) {
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
    }
}

/// Runtime functions named `*_at` take a trailing `&Loc`.
pub(crate) fn takes_loc(path: &str) -> bool {
    path.ends_with("_at")
}
