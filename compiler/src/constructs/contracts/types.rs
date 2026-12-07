//! Contracts for types: hooks (most take `self`, some are static), implemented by records.
//! The expand stage copies default hooks into each record
//! (`constructs/macros/unroll.rs`); this checks what it can't.

use crate::constructs::macros::unroll::{is_type_contract, takes_self};
use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::FuncSig;
use crate::pipeline::sema::types::*;

/// `a` (from the contract, where `Named(contract)` is `Self`) and `b` (from
/// the record) are the same type.
fn same(a: &Type, b: &Type, contract: DefId, me: &Type) -> bool {
    match (a, b) {
        (Type::Named(c, ..), _) if *c == contract => b == me,
        (Type::Optional(x), Type::Optional(y)) | (Type::List(x), Type::List(y)) => {
            same(x, y, contract, me)
        }
        (Type::Tuple(xs), Type::Tuple(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same(x, y, contract, me))
        }
        (Type::Named(x, _, xs), Type::Named(y, _, ys)) => {
            x == y
                && xs.len() == ys.len()
                && xs.iter().zip(ys).all(|(p, q)| same(p, q, contract, me))
        }
        _ => a == b || a.is_error() || b.is_error(),
    }
}

fn params_after_self(sig: &FuncSig) -> &[crate::pipeline::sema::info::ParamSig] {
    match sig.params.first() {
        Some(p) if p.name == "self" => &sig.params[1..],
        _ => &sig.params,
    }
}

impl Checker<'_> {
    pub(crate) fn type_contract_named(&self, t: &TypeExpr) -> Option<DefId> {
        let TypeExprKind::Name { name, args } = &t.kind else {
            return None;
        };
        if !args.is_empty() {
            return None;
        }
        let id = self.typed.res.type_named(t.span.file, &name.name)?;
        is_type_contract(self.typed.res.type_decl(self.module, id)).then_some(id)
    }

    pub(crate) fn is_static_hook(&self, record: DefId, name: &str) -> bool {
        let decl = self.typed.res.type_decl(self.module, record);
        let Some(rel) = &decl.relation else {
            return false;
        };
        rel.targets().any(|t| {
            self.type_contract_named(t).is_some_and(|c| {
                self.typed
                    .res
                    .type_decl(self.module, c)
                    .members
                    .iter()
                    .any(|m| matches!(m, Member::Decl(h) if h.name.name == name && !takes_self(h)))
            })
        })
    }

    pub(crate) fn type_contracts(&mut self) {
        let module = self.module;
        for i in 0..self.typed.types.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            if is_type_contract(decl) {
                self.type_contract_shape(decl);
            }
            if let (Some(imp), Some(rel)) = (self.typed.imp(id), &decl.relation) {
                let is_type = imp
                    .contract
                    .is_some_and(|c| is_type_contract(self.typed.res.type_decl(module, c)));
                if is_type {
                    self.err(
                        Diagnostic::error(rel.target.span, "a contract for types is implemented by records, not modules")
                            .with_note("its hooks take `self`: write `record X implements ...` with the hooks as methods"),
                    );
                }
            }
            if decl.head == DeclHead::Record {
                self.overrides(id, decl);
            }
        }
        let refs: Vec<(crate::driver::span::Span, DefId)> =
            self.typed.type_refs.iter().map(|(s, d)| (*s, *d)).collect();
        for (span, c) in refs {
            let cdecl = self.typed.res.type_decl(module, c);
            if !is_type_contract(cdecl)
                || (span.file == cdecl.span.file
                    && cdecl.span.start <= span.start
                    && span.end <= cdecl.span.end)
            {
                continue;
            }
            let in_relation = module.decls.iter().any(|d| {
                d.relation
                    .as_ref()
                    .is_some_and(|r| r.targets().any(|t| t.span == span))
            });
            if !in_relation {
                self.err(
                    Diagnostic::error(
                        span,
                        format!(
                            "`{}` is a contract for types, and can't be used as a type yet",
                            cdecl.name.name
                        ),
                    )
                    .with_note("call its hooks on a value whose record implements it"),
                );
            }
        }
    }

    fn type_contract_shape(&mut self, decl: &Decl) {
        if let Some(tp) = decl.type_params.first() {
            self.err(Diagnostic::error(
                tp.span,
                "a contract for types can't have type parameters yet",
            ));
        }
        for m in &decl.members {
            match m {
                Member::Field(f) => self.err(
                    Diagnostic::error(f.span, "a contract for types has only hooks, not constants")
                        .with_note("a constant would belong to a contract for modules"),
                ),
                Member::Decl(_) => {}
                Member::Const(_) => {}
            }
        }
    }

    /// The one compiler-known contract (`Eq`, `Checked` or `Json`) among
    /// what `implements` names; contracts for types are checked elsewhere.
    pub(crate) fn builtin_relation<'r>(
        &mut self,
        rel: &'r Relation,
        noun: &str,
    ) -> Option<&'r TypeExpr> {
        let mut builtin: Option<&TypeExpr> = None;
        for target in rel.targets() {
            if self.type_contract_named(target).is_some() {
                if noun != "record" {
                    self.err(Diagnostic::error(
                        target.span,
                        "only records implement contracts for types",
                    ));
                }
                continue;
            }
            if let Some(first) = builtin {
                self.err(
                    Diagnostic::error(
                        target.span,
                        format!("a {noun} implements at most one of `Eq`, `Checked` and `Json`"),
                    )
                    .with_label(first.span, "already implemented here"),
                );
                continue;
            }
            builtin = Some(target);
        }
        builtin
    }

    /// Each method a record writes for a hook has the hook's signature.
    fn overrides(&mut self, id: DefId, decl: &Decl) {
        let Some(rel) = &decl.relation else {
            return;
        };
        let Some(info) = self.typed.any_record(id).cloned() else {
            return;
        };
        let params = &self.typed.types[id.0 as usize].params;
        let me = Type::Named(
            id,
            decl.name.name.as_str().into(),
            params
                .iter()
                .map(|p| Type::Param(p.id, p.name.as_str().into()))
                .collect(),
        );
        for target in rel.targets() {
            let Some(cid) = self.type_contract_named(target) else {
                continue;
            };
            let Some(cinfo) = self.typed.contract(cid).cloned() else {
                continue;
            };
            for hook in &cinfo.hooks {
                let Some(&(_, f)) = info.funcs.iter().find(|(n, _)| *n == hook.name) else {
                    continue;
                };
                let (Some(want), Some(got)) = (
                    self.typed.sigs[hook.func.0 as usize].clone(),
                    self.typed.sigs[f.0 as usize].clone(),
                ) else {
                    continue;
                };
                let (wp, gp) = (params_after_self(&want), params_after_self(&got));
                let fits = wp.len() == gp.len()
                    && wp.iter().zip(gp).all(|(a, b)| same(&a.ty, &b.ty, cid, &me))
                    && same(&want.ret, &got.ret, cid, &me);
                if fits {
                    continue;
                }
                let method = self.typed.res.func_decl(self.module, f);
                let hook_decl = self.typed.res.func_decl(self.module, hook.func);
                let shown = |s: &FuncSig| {
                    let selfs = s.params.first().is_some_and(|p| p.name == "self");
                    let ps: Vec<String> = selfs
                        .then(|| "self".to_string())
                        .into_iter()
                        .chain(
                            params_after_self(s)
                                .iter()
                                .map(|p| format!("{}: {}", p.name, p.ty)),
                        )
                        .collect();
                    format!("def {}({}) -> {}", hook.name, ps.join(", "), s.ret)
                };
                self.err(
                    Diagnostic::error(
                        method.name.span,
                        format!(
                            "`{}` must have the signature of the hook in `{}`",
                            hook.name,
                            target_name(target)
                        ),
                    )
                    .with_label(hook_decl.name.span, "the hook")
                    .with_note(format!("the hook is `{}`", shown(&want))),
                );
            }
        }
    }
}

fn target_name(t: &TypeExpr) -> String {
    match &t.kind {
        TypeExprKind::Name { name, .. } => name.name.clone(),
        _ => String::new(),
    }
}
