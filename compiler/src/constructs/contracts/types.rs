//! Contracts for types: hooks (most take `self`, some are static), implemented by records.
//! The expand stage copies default hooks into each record
//! (`constructs/macros/unroll.rs`); this checks what it can't.

use crate::constructs::macros::unroll::is_type_contract;
use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::TypeKind;
use crate::pipeline::sema::info::{FuncSig, ParamSig};
use crate::pipeline::sema::typed::{CallKind, MemberRef};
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
        let TypeExprKind::Name { name, .. } = &t.kind else {
            return None;
        };
        let id = self.typed.res.type_named(t.span.file, &name.name)?;
        is_type_contract(self.typed.res.type_decl(self.module, id)).then_some(id)
    }

    /// The type arguments written after the contract `c` in `t`
    /// (`Model[UserId]`), in the current type parameter scope.
    pub(crate) fn contract_args(&mut self, t: &TypeExpr, c: DefId) -> Vec<Type> {
        let TypeExprKind::Name { name, args } = &t.kind else {
            return Vec::new();
        };
        let want = self.typed.types[c.0 as usize].params.len();
        let got: Vec<Type> = args.iter().map(|a| self.lower(a, false)).collect();
        if got.len() == want {
            return got;
        }
        let msg = if want == 0 {
            format!("`{}` doesn't take type arguments", name.name)
        } else {
            let names: Vec<&str> = self.typed.types[c.0 as usize]
                .params
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            format!(
                "`{}` takes {want} type argument{}, as in `{}[{}]`",
                name.name,
                if want == 1 { "" } else { "s" },
                name.name,
                names.join(", ")
            )
        };
        self.err(Diagnostic::error(t.span, msg));
        vec![Type::Error; want]
    }

    /// What each record and enum implements, with the contract's type
    /// arguments: `Typed::type_impls`. A type implements a contract once.
    pub(crate) fn record_contracts(&mut self) {
        let module = self.module;
        for i in 0..self.typed.types.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            if !matches!(decl.head, DeclHead::Record | DeclHead::Enum) {
                continue;
            }
            let mark = self.tparams.len();
            let params = self.typed.types[i].params.clone();
            self.push_tparams(&params);
            let mut found: Vec<(DefId, Vec<Type>)> = Vec::new();
            for target in decl.relation.iter().flat_map(|r| r.targets()) {
                let Some(c) = self.type_contract_named(target) else {
                    continue;
                };
                let args = self.contract_args(target, c);
                if found.iter().any(|(x, _)| *x == c) {
                    let name = self.typed.types[c.0 as usize].name.clone();
                    self.err(Diagnostic::error(
                        target.span,
                        format!("`{}` implements `{name}` twice", decl.name.name),
                    ));
                    continue;
                }
                found.push((c, args));
            }
            self.tparams.truncate(mark);
            self.typed.type_impls.insert(id, found);
        }
    }

    pub(crate) fn bound_hook_call(
        &mut self,
        call: &Expr,
        base: &Expr,
        name: &Ident,
        args: &[Arg],
        param: &Type,
        receiver: bool,
    ) -> Type {
        let Type::Param(pid, pname) = param else {
            return Type::Error;
        };
        let n = &name.name;
        let found = self
            .typed
            .param_contracts
            .get(pid)
            .into_iter()
            .flatten()
            .find_map(|(c, cargs)| {
                let h = self
                    .typed
                    .contract(*c)?
                    .hooks
                    .iter()
                    .find(|h| h.name == *n)?;
                Some((*c, cargs.clone(), h.func))
            });
        let Some((cid, cargs, hook)) = found else {
            let mut d = Diagnostic::error(name.span, format!("`{pname}` has no hook `{n}`"));
            d = d.with_note(format!(
                "a generic type only has the hooks of its bound, as in `{pname}: Contract`"
            ));
            self.err(d);
            self.synth_args(args);
            return Type::Error;
        };
        let Some(sig) = self.typed.sigs[hook.0 as usize].clone() else {
            self.synth_args(args);
            return Type::Error;
        };
        self.typed
            .member_refs
            .insert(name.span, MemberRef::Func(hook));
        let decl = self.typed.res.func_decl(self.module, hook);
        let selfish = sig.params.first().is_some_and(|p| p.name == "self");
        if receiver && !selfish {
            let b = self.short(base, "x");
            self.err(
                Diagnostic::error(
                    name.span,
                    format!("`{n}` takes no `self`, so it can't be called on a value"),
                )
                .with_note(format!("call it on the type parameter: `{pname}.{n}(...)`")),
            );
            let _ = b;
            self.synth_args(args);
            return Type::Error;
        }
        let cmap = self.typed.types[cid.0 as usize].instance(&cargs);
        let params: Vec<ParamSig> = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| ParamSig {
                name: p.name.clone(),
                span: p.span,
                ty: if i == 0 && selfish {
                    param.clone()
                } else {
                    p.ty.subst(&cmap).replace_named(cid, param)
                },
            })
            .collect();
        self.typed.calls.insert(
            call.span,
            CallKind::BoundHook {
                hook,
                contract: cid,
                args: cargs,
                tparam: pname.to_string(),
                receiver,
            },
        );
        let fname = format!("{pname}.{n}");
        let rest = if receiver { &params[1..] } else { &params[..] };
        self.args(call, &fname, Some(decl.name.span), rest, args, &mut None);
        sig.ret.subst(&cmap).replace_named(cid, param)
    }

    pub(crate) fn implements_contract(&self, t: &Type, c: DefId) -> bool {
        match t {
            Type::Error => true,
            Type::Param(p, _) => self
                .typed
                .param_contracts
                .get(p)
                .is_some_and(|cs| cs.iter().any(|(x, _)| *x == c)),
            Type::Named(id, _, args) => {
                let decl = self.typed.res.type_decl(self.module, *id);
                let wraps_json = self.is_json_contract(c)
                    && self
                        .typed
                        .any_record(*id)
                        .and_then(|r| r.base.as_ref())
                        .is_some_and(|base| self.implements_contract(base, c));
                wraps_json
                    || matches!(decl.head, DeclHead::Record | DeclHead::Enum)
                        && decl
                            .relation
                            .iter()
                            .flat_map(|r| r.targets())
                            .any(|t| self.type_contract_named(t) == Some(c))
                        && (!self
                            .typed
                            .res
                            .type_decl(self.module, c)
                            .type_params
                            .is_empty()
                            || args.iter().all(|a| self.implements_contract(a, c)))
            }
            Type::Int | Type::Float | Type::Str | Type::Bool | Type::Date | Type::DateTime => {
                self.is_json_contract(c)
            }
            Type::List(x) | Type::Optional(x) => {
                self.is_json_contract(c) && self.implements_contract(x, c)
            }
            _ => false,
        }
    }

    /// The type arguments `t` implements the contract `c` with
    /// (`implements Model[UserId]`), or `None` if it doesn't implement it.
    pub(crate) fn impl_args(&self, t: &Type, c: DefId) -> Option<Vec<Type>> {
        match t {
            Type::Param(p, _) => self
                .typed
                .param_contracts
                .get(p)?
                .iter()
                .find(|(x, _)| *x == c)
                .map(|(_, a)| a.clone()),
            Type::Named(id, _, targs) => {
                let map = self.typed.types[id.0 as usize].instance(targs);
                let (_, args) = self
                    .typed
                    .type_impls
                    .get(id)?
                    .iter()
                    .find(|(x, _)| *x == c)?;
                Some(args.iter().map(|a| a.subst(&map)).collect())
            }
            _ => None,
        }
    }

    /// Whether `c` is the `Json` contract of the shipped `json` module, which
    /// the built-in types and single-value records implement.
    pub(crate) fn is_json_contract(&self, c: DefId) -> bool {
        self.typed.res.library_item("json", "Json") == Some(c)
    }

    pub(crate) fn contract_bound_error(
        &mut self,
        at: crate::driver::span::Span,
        t: &Type,
        param: &str,
        what: &str,
        c: DefId,
        want: &[Type],
    ) {
        if self
            .diags
            .iter()
            .any(|d| d.span.file == at.file && d.span.start == at.start && d.span.end == at.end)
        {
            return;
        }
        let mut cname = self.typed.types[c.0 as usize].name.clone();
        if !want.is_empty() {
            let shown: Vec<String> = want.iter().map(|a| a.to_string()).collect();
            cname = format!("{cname}[{}]", shown.join(", "));
        }
        let mut d = Diagnostic::error(
            at,
            format!("`{t}` can't be used for `{param}`, which must implement `{cname}`"),
        )
        .with_primary_label(format!(
            "`{what}` needs `{param}: {cname}`, but this is `{t}`"
        ));
        if let Type::Named(id, rn, args) = t {
            if self.typed.record(*id).is_some() {
                d = if args.is_empty() {
                    d.with_note(format!("declare it as `record {rn} implements {cname}:`"))
                } else {
                    d.with_note(format!(
                        "`{rn}` implements `{cname}` only when its type arguments do"
                    ))
                };
            }
        }
        self.err(d);
    }

    pub(crate) fn contract_args_hold(&mut self, at: &Ident, record: DefId, args: &[Type]) {
        let decl = self.typed.res.type_decl(self.module, record);
        let cs: Vec<DefId> = decl
            .relation
            .iter()
            .flat_map(|r| r.targets())
            .filter_map(|t| self.type_contract_named(t))
            .filter(|c| {
                self.typed
                    .res
                    .type_decl(self.module, *c)
                    .type_params
                    .is_empty()
            })
            .collect();
        for c in cs {
            for a in args {
                if !self.implements_contract(a, c) {
                    let rn = self.typed.types[record.0 as usize].name.clone();
                    let cn = self.typed.types[c.0 as usize].name.clone();
                    self.err(
                        Diagnostic::error(
                            at.span,
                            format!("`{a}` doesn't implement `{cn}`, which `{rn}` needs of its type arguments"),
                        )
                        .with_note(format!("`{rn}` implements `{cn}` only when its type arguments do")),
                    );
                    return;
                }
            }
        }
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
            if matches!(decl.head, DeclHead::Record | DeclHead::Enum) {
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

    /// The one compiler-known contract (`Checked`) among
    /// what `implements` names; contracts for types are checked elsewhere.
    pub(crate) fn builtin_relation<'r>(
        &mut self,
        rel: &'r Relation,
        noun: &str,
    ) -> Option<&'r TypeExpr> {
        let mut builtin: Option<&TypeExpr> = None;
        for target in rel.targets() {
            if self.type_contract_named(target).is_some() {
                continue;
            }
            if let Some(first) = builtin {
                self.err(
                    Diagnostic::error(
                        target.span,
                        format!("`Checked` is the only contract the compiler provides, so a {noun} can't implement a second one"),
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
        let funcs = match &self.typed.types[id.0 as usize].kind {
            TypeKind::Record(r) => r.funcs.clone(),
            TypeKind::Enum(e) => e.funcs.clone(),
            _ => return,
        };
        let impls = self.typed.type_impls.get(&id).cloned().unwrap_or_default();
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
            let cargs = impls
                .iter()
                .find(|(c, _)| *c == cid)
                .map(|(_, a)| a.clone())
                .unwrap_or_default();
            let cmap = self.typed.types[cid.0 as usize].instance(&cargs);
            for hook in &cinfo.hooks {
                let Some(&(_, f)) = funcs.iter().find(|(n, _)| *n == hook.name) else {
                    continue;
                };
                let (Some(mut want), Some(got)) = (
                    self.typed.sigs[hook.func.0 as usize].clone(),
                    self.typed.sigs[f.0 as usize].clone(),
                ) else {
                    continue;
                };
                for p in &mut want.params {
                    p.ty = p.ty.subst(&cmap);
                }
                want.ret = want.ret.subst(&cmap);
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
