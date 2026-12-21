//! Contracts for types: hooks (most take `self`, some are static), implemented by records.
//! The expand stage copies default hooks into each record
//! (`constructs/macros/unroll.rs`); this checks what it can't.

use crate::constructs::macros::unroll::is_type_contract;
use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::{FuncSig, ParamSig};
use crate::pipeline::sema::info::{TypeKind, TypeParamInfo};
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::typed::Typed;
use crate::pipeline::sema::typed::{CallKind, MemberRef};
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::{v, Kind, Node};

fn named_types(t: &Type, out: &mut Vec<DefId>) {
    match t {
        Type::Named(id, _, args) => {
            out.push(*id);
            args.iter().for_each(|a| named_types(a, out));
        }
        Type::Optional(x) | Type::List(x) => named_types(x, out),
        Type::Dict(k, v) => {
            named_types(k, out);
            named_types(v, out);
        }
        Type::Tuple(xs) | Type::Union(xs) | Type::Rust(_, xs) => {
            xs.iter().for_each(|a| named_types(a, out))
        }
        _ => {}
    }
}

/// `a` (from the contract, where `Named(contract)` is `Self`) and `b` (from
/// the record) are the same type.
fn same(a: &Type, b: &Type, contract: DefId, me: &Type) -> bool {
    match (a, b) {
        (Type::Named(c, ..), _) if *c == contract => b == me,
        (Type::Optional(x), Type::Optional(y)) | (Type::List(x), Type::List(y)) => {
            same(x, y, contract, me)
        }
        (Type::Dict(k, v), Type::Dict(k2, v2)) => {
            same(k, k2, contract, me) && same(v, v2, contract, me)
        }
        (Type::Tuple(xs), Type::Tuple(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same(x, y, contract, me))
        }
        (Type::Union(_), Type::Union(_)) => {
            let a = a.replace_named(contract, me);
            a == *b || a.has_error() || b.has_error()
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

/// An implementation declared outside its type that applies to a type:
/// its contract's arguments, and what its parameters stood for.
pub(crate) struct ExtMatch {
    pub imp: DefId,
    pub args: Vec<Type>,
    pub binds: Vec<(TypeParamId, Type)>,
}

/// Binds the parameters `params` in `pat` so that it is `t`.
fn bind_pattern(
    pat: &Type,
    t: &Type,
    params: &[TypeParamInfo],
    binds: &mut Vec<(TypeParamId, Type)>,
) -> bool {
    let all = |ps: &[Type], ts: &[Type], binds: &mut Vec<(TypeParamId, Type)>| {
        ps.len() == ts.len()
            && ps
                .iter()
                .zip(ts)
                .all(|(p, t)| bind_pattern(p, t, params, binds))
    };
    match (pat, t) {
        (Type::Param(id, _), _) if params.iter().any(|p| p.id == *id) => {
            match binds.iter().find(|(b, _)| b == id) {
                Some((_, have)) => have == t,
                None => {
                    binds.push((*id, t.clone()));
                    true
                }
            }
        }
        (Type::Optional(a), Type::Optional(b)) | (Type::List(a), Type::List(b)) => {
            bind_pattern(a, b, params, binds)
        }
        (Type::Dict(k, v), Type::Dict(k2, v2)) => {
            bind_pattern(k, k2, params, binds) && bind_pattern(v, v2, params, binds)
        }
        (Type::Tuple(a), Type::Tuple(b)) | (Type::Union(a), Type::Union(b)) => all(a, b, binds),
        (Type::Named(i, _, a), Type::Named(j, _, b)) => i == j && all(a, b, binds),
        (Type::Rust(i, a), Type::Rust(j, b)) => i == j && all(a, b, binds),
        _ => pat == t,
    }
}

impl Typed {
    /// A record over `Base` that declares `implements C` and writes none of
    /// `C`'s hooks takes the implementation `Base` has outside its declaration.
    pub(crate) fn delegates(&self, tree: &[Node], id: DefId, c: DefId) -> bool {
        let Some(base) = self.wrapped_base(id) else {
            return false;
        };
        let decl = self.res.type_parts(tree, id);
        let writes = |name: &str| {
            decl.members().items().any(
                |m| matches!(m, v::Member::Decl(d) if d.node().part("name").text.as_ref() == name),
            )
        };
        !self.ext_matches(base, c).is_empty()
            && !self
                .contract(c)
                .is_some_and(|ci| ci.hooks.iter().any(|h| writes(&h.name)))
    }

    /// The implementations outside their type's declaration that apply to
    /// `t` for contract `c`, whatever their parameters' bounds.
    pub(crate) fn ext_matches(&self, t: &Type, c: DefId) -> Vec<ExtMatch> {
        if t.is_error() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, info) in self.types.iter().enumerate() {
            let TypeKind::Impl(imp) = &info.kind else {
                continue;
            };
            let (Some(target), Some(contract)) = (&imp.target, imp.contract) else {
                continue;
            };
            let mut binds = Vec::new();
            if contract == c && bind_pattern(target, t, &info.params, &mut binds) {
                let args = imp.args.iter().map(|a| a.subst(&binds)).collect();
                out.push(ExtMatch {
                    imp: DefId(i as u32),
                    args,
                    binds,
                });
            }
        }
        out
    }
}

/// What a parameter of an implementation was bound by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bound {
    Contract(DefId),
    Eq,
    Ord,
}

/// The type, parameter name, bound and contract arguments of a bound that failed.
pub(crate) type BoundFailure = (Type, String, Bound, Vec<Type>);

impl Checker<'_> {
    /// Whether the parameters of the implementation `m` got types that meet
    /// their bounds, naming the first one that doesn't.
    pub(crate) fn ext_bounds(&self, m: &ExtMatch) -> Result<(), Box<BoundFailure>> {
        for p in &self.typed.types[m.imp.0 as usize].params {
            let Some((_, t)) = m.binds.iter().find(|(id, _)| *id == p.id) else {
                continue;
            };
            for (c, cargs) in self.typed.param_contracts.get(&p.id).into_iter().flatten() {
                if !self.implements_contract(t, *c) {
                    let want = cargs.iter().map(|a| a.subst(&m.binds)).collect();
                    return Err(Box::new((
                        t.clone(),
                        p.name.clone(),
                        Bound::Contract(*c),
                        want,
                    )));
                }
            }
            let flag = if p.eq && !self.typed.is_eq(t) {
                Some(Bound::Eq)
            } else if p.ord && !self.typed.is_ord(t) {
                Some(Bound::Ord)
            } else {
                None
            };
            if let Some(b) = flag {
                return Err(Box::new((t.clone(), p.name.clone(), b, Vec::new())));
            }
        }
        Ok(())
    }

    /// The first implementation outside the type's declaration that makes
    /// `t` implement `c`.
    pub(crate) fn ext_impl(&self, t: &Type, c: DefId) -> Option<ExtMatch> {
        self.typed
            .ext_matches(t, c)
            .into_iter()
            .find(|m| self.ext_bounds(m).is_ok())
    }

    /// An implementation outside its type's declaration must be in the
    /// module of the type, of the contract, or of a type named in the
    /// contract's arguments, and only one may apply to a type.
    pub(crate) fn check_coherence(&mut self, id: DefId) {
        let decl = self.typed.res.type_parts(self.tree, id);
        if decl.broken().is_some() {
            return;
        }
        let imp = self.typed.imp(id).cloned().expect("an implementation");
        let (Some(target), Some(c)) = (imp.target.clone(), imp.contract) else {
            return;
        };
        if target.is_error() {
            return;
        }
        if matches!(target, Type::Param(..) | Type::Fn { .. }) {
            self.err(Diagnostic::error(
                decl.value()
                    .as_ref()
                    .map_or(decl.name().span(), |v| v.span()),
                format!("`{target}` can't implement a contract"),
            ));
            return;
        }
        if self.typed.res.known(Known::Ord) == Some(c) {
            self.err(
                Diagnostic::error(
                    decl.name().span(),
                    format!("`{target}` can't implement `Ord` outside its declaration"),
                )
                .with_note("write `implements Ord, Display` on the record or enum, with its `compare` and `display`"),
            );
            return;
        }
        let here = self.typed.res.type_module(id);
        let mut allowed = vec![self.typed.res.type_module(c)];
        let mut named = Vec::new();
        for a in &imp.args {
            named_types(a, &mut named);
        }
        if let Type::Named(t, ..) = &target {
            named.push(*t);
        }
        allowed.extend(named.iter().map(|t| self.typed.res.type_module(*t)));
        if !allowed.contains(&here) {
            let cname = self.typed.types[c.0 as usize].name.clone();
            self.err(
                Diagnostic::error(
                    decl.name().span(),
                    format!("this module can't implement `{cname}` for `{target}`"),
                )
                .with_note(
                    "an implementation outside a type's declaration must be in the module of the type, of the contract, or of a type in the contract's arguments",
                ),
            );
            return;
        }
        for other in 0..id.0 {
            let o = DefId(other);
            let Some(oi) = self.typed.imp(o) else {
                continue;
            };
            let (Some(ot), Some(oc)) = (&oi.target, oi.contract) else {
                continue;
            };
            if oc != c {
                continue;
            }
            let params = &self.typed.types[o.0 as usize].params;
            let mut binds = Vec::new();
            let mine = &self.typed.types[id.0 as usize].params;
            let mut back = Vec::new();
            let overlap = (bind_pattern(ot, &target, params, &mut binds)
                && oi
                    .args
                    .iter()
                    .map(|a| a.subst(&binds))
                    .eq(imp.args.iter().cloned()))
                || (bind_pattern(&target, ot, mine, &mut back)
                    && imp
                        .args
                        .iter()
                        .map(|a| a.subst(&back))
                        .eq(oi.args.iter().cloned()));
            if overlap {
                let cname = self.contract_type(c, &imp.args);
                self.err(
                    Diagnostic::error(
                        decl.name().span(),
                        format!("`{target}` already implements `{cname}`"),
                    )
                    .with_label(
                        self.typed.res.type_parts(self.tree, o).name().span(),
                        "first implemented here",
                    )
                    .with_note("a type implements a contract once in the whole program"),
                );
                return;
            }
        }
        if let Type::Named(t, ..) = &target {
            let twice = self
                .typed
                .type_impls
                .get(t)
                .is_some_and(|is| is.iter().any(|(x, a)| *x == c && *a == imp.args));
            if twice {
                let cname = self.contract_type(c, &imp.args);
                self.err(Diagnostic::error(
                    decl.name().span(),
                    format!("`{target}` already implements `{cname}` in its declaration"),
                ));
            }
        }
    }

    pub(crate) fn type_contract_named(&self, t: v::TypeExpr) -> Option<DefId> {
        let name = type_name(t)?;
        let id = self.typed.res.type_named(t.span().file, name)?;
        is_type_contract(self.typed.res.type_node(self.tree, id)).then_some(id)
    }

    /// The type arguments written after the contract `c` in `t`
    /// (`Model[UserId]`), in the current type parameter scope.
    pub(crate) fn contract_args(&mut self, t: v::TypeExpr, c: DefId) -> Vec<Type> {
        let v::TypeExpr::TName(tn) = t else {
            return Vec::new();
        };
        let name = tn.name();
        let want = self.typed.types[c.0 as usize].params.len();
        let got: Vec<Type> = tn.args().map(|a| self.lower(a, false)).collect();
        if got.len() == want {
            return got;
        }
        let msg = if want == 0 {
            format!("`{name}` doesn't take type arguments")
        } else {
            let names: Vec<&str> = self.typed.types[c.0 as usize]
                .params
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            format!(
                "`{name}` takes {want} type argument{}, as in `{name}[{}]`",
                if want == 1 { "" } else { "s" },
                names.join(", ")
            )
        };
        self.err(Diagnostic::error(t.span(), msg));
        vec![Type::Error; want]
    }

    /// What each record and enum implements, with the contract's type
    /// arguments: `Typed::type_impls`. A type implements a contract once.
    pub(crate) fn record_contracts(&mut self) {
        let module = self.tree;
        for i in 0..self.typed.types.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_parts(module, id);
            if !matches!(decl.kind(), Kind::Record | Kind::Enum) {
                continue;
            }
            let mark = self.tparams.len();
            let params = self.typed.types[i].params.clone();
            self.push_tparams(&params);
            let mut found: Vec<(DefId, Vec<Type>)> = Vec::new();
            for target in implemented(decl) {
                let Some(c) = self.type_contract_named(target) else {
                    continue;
                };
                let args = self.contract_args(target, c);
                if found.iter().any(|(x, _)| *x == c) {
                    let name = self.typed.types[c.0 as usize].name.clone();
                    self.err(Diagnostic::error(
                        target.span(),
                        format!("`{}` implements `{name}` twice", decl.name().text()),
                    ));
                    continue;
                }
                self.wrapped_hooks_present(id, decl, c, target);
                found.push((c, args));
            }
            self.tparams.truncate(mark);
            let ord_at = self.typed.res.known(Known::Ord).and_then(|ord| {
                implemented(decl).find(|t| self.type_contract_named(*t) == Some(ord))
            });
            self.typed.type_impls.insert(id, found);
            if let Some(at) = ord_at {
                let name = decl.name().text().to_string();
                if !self
                    .typed
                    .is_printable(&Type::Named(id, name.as_str().into(), Vec::new()))
                {
                    self.err(Diagnostic::error(
                        at.span(),
                        format!("`{name}` implements `Ord`, so it needs `Display` too: add `Display` to its `implements` and a `def display(self) -> str`"),
                    ));
                }
            }
        }
    }

    /// A record over a value skips the expand stage's "needs a method" error
    /// for a required hook: it may share its base's implementation.
    fn wrapped_hooks_present(&mut self, id: DefId, decl: v::DeclParts, c: DefId, at: v::TypeExpr) {
        let Some(base) = self.typed.wrapped_base(id).cloned() else {
            return;
        };
        if decl.value().is_none() || self.typed.delegates(self.tree, id, c) {
            return;
        }
        let Some(ci) = self.typed.contract(c).cloned() else {
            return;
        };
        let cname = self.typed.types[c.0 as usize].name.clone();
        for h in &ci.hooks {
            let written = decl
                .members()
                .items()
                .any(|m| matches!(m, v::Member::Decl(d) if d.node().part("name").text.as_ref() == h.name));
            if !written && h.required {
                self.err(
                    Diagnostic::error(
                        at.span(),
                        format!(
                            "`{}` implements `{cname}`, so it needs a method `{}`",
                            decl.name().text(),
                            h.name
                        ),
                    )
                    .with_note(format!(
                        "`{base}` doesn't implement `{cname}` for it to share"
                    )),
                );
                return;
            }
        }
    }

    pub(crate) fn bound_hook_call(
        &mut self,
        call: v::Expr,
        base: v::Expr,
        name: v::Name,
        args: &[v::Arg],
        param: &Type,
        receiver: bool,
    ) -> Type {
        let Type::Param(pid, pname) = param else {
            return Type::Error;
        };
        let n = &name.text();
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
            let mut d = Diagnostic::error(name.span(), format!("`{pname}` has no hook `{n}`"));
            d = d.with_note(format!(
                "a generic type only has the hooks of its bound, as in `{pname}: Contract`"
            ));
            self.err(d);
            self.synth_args(args);
            return Type::Error;
        };
        let kind = CallKind::BoundHook {
            hook,
            contract: cid,
            args: cargs.clone(),
            tparam: pname.to_string(),
            receiver,
        };
        self.finish_hook_call(
            call,
            base,
            name,
            args,
            param,
            (cid, cargs, hook),
            receiver,
            kind,
        )
    }

    /// `x.hook(args)` where `x`'s type `t` gets the hook from an
    /// implementation outside its declaration (`int implements SqlValue`),
    /// or `None` when none does.
    pub(crate) fn ext_hook_call(
        &mut self,
        call: v::Expr,
        base: v::Expr,
        name: v::Name,
        args: &[v::Arg],
        t: &Type,
    ) -> Option<Type> {
        let (cid, cargs, hook) = self.ext_hook(t, name.text())?;
        let kind = CallKind::TypeHook {
            hook,
            contract: cid,
            args: cargs.clone(),
        };
        Some(self.finish_hook_call(call, base, name, args, t, (cid, cargs, hook), true, kind))
    }

    /// The contract, its arguments and the hook named `n` that `t` gets
    /// from an implementation outside its declaration, or by sharing its
    /// base's (a record over a value that writes no hooks).
    fn ext_hook(&self, t: &Type, n: &str) -> Option<(DefId, Vec<Type>, FuncId)> {
        if matches!(t, Type::Param(..) | Type::Error) {
            return None;
        }
        for (i, info) in self.typed.types.iter().enumerate() {
            let TypeKind::Contract(ci) = &info.kind else {
                continue;
            };
            let Some(h) = ci.hooks.iter().find(|h| h.name == n) else {
                continue;
            };
            let c = DefId(i as u32);
            let shared =
                matches!(t, Type::Named(id, ..) if self.typed.delegates(self.tree, *id, c));
            let args = match self.ext_impl(t, c) {
                Some(m) => m.args,
                None if shared => self.impl_args(t, c)?,
                None => continue,
            };
            return Some((c, args, h.func));
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_hook_call(
        &mut self,
        call: v::Expr,
        base: v::Expr,
        name: v::Name,
        args: &[v::Arg],
        param: &Type,
        (cid, cargs, hook): (DefId, Vec<Type>, FuncId),
        receiver: bool,
        kind: CallKind,
    ) -> Type {
        let n = &name.text();
        let pname = param.to_string();
        let Some(sig) = self.typed.sigs[hook.0 as usize].clone() else {
            self.synth_args(args);
            return Type::Error;
        };
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Func(hook));
        let decl = self.typed.res.func_parts(self.tree, hook);
        let selfish = sig.params.first().is_some_and(|p| p.name == "self");
        if receiver && !selfish {
            let b = self.short(base, "x");
            self.err(
                Diagnostic::error(
                    name.span(),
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
        self.typed.calls.insert(call.span(), kind);
        self.note_hook_call(call.span(), cid, n);
        let fname = format!("{pname}.{n}");
        let rest = if receiver { &params[1..] } else { &params[..] };
        self.args(
            call,
            &fname,
            Some(decl.name().span()),
            rest,
            args,
            &mut None,
        );
        sig.ret.subst(&cmap).replace_named(cid, param)
    }

    pub(crate) fn implements_contract(&self, t: &Type, c: DefId) -> bool {
        if self.typed.res.known(Known::Display) == Some(c) {
            return self.typed.is_printable(t);
        }
        if self.typed.res.known(Known::Ord) == Some(c) {
            return self.typed.is_ord(t);
        }
        self.declared_contract(t, c) || self.ext_impl(t, c).is_some()
    }

    fn declared_contract(&self, t: &Type, c: DefId) -> bool {
        match t {
            Type::Error => true,
            Type::Param(p, _) => self
                .typed
                .param_contracts
                .get(p)
                .is_some_and(|cs| cs.iter().any(|(x, _)| *x == c)),
            Type::Named(..) | Type::List(_) | Type::Dict(..) => {
                let Some((id, args)) = self.typed.decl_of(t) else {
                    return false;
                };
                let decl = self.typed.res.type_parts(self.tree, id);
                let wraps_json = self.is_json_contract(c)
                    && self
                        .typed
                        .any_record(id)
                        .and_then(|r| r.base.as_ref())
                        .is_some_and(|base| self.implements_contract(base, c));
                wraps_json
                    || matches!(decl.kind(), Kind::Record | Kind::Enum)
                        && implemented(decl).any(|t| self.type_contract_named(t) == Some(c))
                        && (self
                            .typed
                            .res
                            .type_parts(self.tree, c)
                            .tparams()
                            .items()
                            .next()
                            .is_some()
                            || self.typed.is_value_type(id)
                            || args.iter().all(|a| self.implements_contract(a, c)))
                    || matches!(t, Type::List(x) if self.is_json_contract(c) && self.implements_contract(x, c))
                    || matches!(t, Type::Dict(k, x) if self.typed.is_str(k) && self.is_json_contract(c) && self.implements_contract(x, c))
            }
            Type::Date | Type::DateTime => self.is_json_contract(c),
            Type::Rust(n, _) if matches!(&**n, "i64" | "f64" | "bool" | "Str") => {
                self.is_json_contract(c)
            }
            Type::Optional(x) => self.is_json_contract(c) && self.implements_contract(x, c),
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
            Type::Named(..) | Type::List(_) | Type::Dict(..) => {
                let (id, targs) = self.typed.decl_of(t)?;
                let map = self.typed.types[id.0 as usize].instance(&targs);
                let own = self
                    .typed
                    .type_impls
                    .get(&id)
                    .and_then(|is| is.iter().find(|(x, _)| *x == c));
                match own {
                    Some((_, args)) => Some(args.iter().map(|a| a.subst(&map)).collect()),
                    None => self
                        .typed
                        .ext_matches(t, c)
                        .into_iter()
                        .next()
                        .map(|m| m.args),
                }
            }
            _ => self
                .typed
                .ext_matches(t, c)
                .into_iter()
                .next()
                .map(|m| m.args),
        }
    }

    /// Whether `c` is the `Json` contract of the shipped `json` module, which
    /// the built-in types and single-value records implement.
    pub(crate) fn is_json_contract(&self, c: DefId) -> bool {
        self.typed.res.library_item("json", "Json") == Some(c)
    }

    /// Reports the bound of the implementation `m` that its match for `t`
    /// doesn't meet, if one.
    pub(crate) fn report_ext_bounds(
        &mut self,
        m: &ExtMatch,
        at: crate::driver::span::Span,
        t: &Type,
    ) {
        let Err(failed) = self.ext_bounds(m) else {
            return;
        };
        let (found, param, bound, want) = *failed;
        match bound {
            Bound::Contract(c) => {
                self.contract_bound_error(at, &found, &param, &t.to_string(), c, &want)
            }
            Bound::Eq | Bound::Ord => {
                let name = if bound == Bound::Eq { "Eq" } else { "Ord" };
                self.err(
                    Diagnostic::error(
                        at,
                        format!("`{found}` can't be used for `{param}`, which must be `{name}`"),
                    )
                    .with_primary_label(format!(
                        "`{t}` needs `{param}: {name}`, but this is `{found}`"
                    )),
                );
            }
        }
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

    pub(crate) fn contract_args_hold(&mut self, at: v::Name, record: DefId, args: &[Type]) {
        if self.typed.is_value_type(record) {
            return;
        }
        let decl = self.typed.res.type_parts(self.tree, record);
        let cs: Vec<DefId> = implemented(decl)
            .filter_map(|t| self.type_contract_named(t))
            .filter(|c| {
                self.typed
                    .res
                    .type_parts(self.tree, *c)
                    .tparams()
                    .items()
                    .next()
                    .is_none()
            })
            .collect();
        for c in cs {
            for a in args {
                if !self.implements_contract(a, c) {
                    let rn = self.typed.types[record.0 as usize].name.clone();
                    let cn = self.typed.types[c.0 as usize].name.clone();
                    self.err(
                        Diagnostic::error(
                            at.span(),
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
        let module = self.tree;
        for i in 0..self.typed.types.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_parts(module, id);
            if is_type_contract(decl.node()) {
                self.type_contract_shape(decl);
            }
            if let (Some(imp), Some(rel)) = (
                self.typed.imp(id).filter(|i| i.target.is_none()),
                relation(decl),
            ) {
                let is_type = imp
                    .contract
                    .is_some_and(|c| is_type_contract(self.typed.res.type_parts(module, c).node()));
                if is_type {
                    self.err(
                        Diagnostic::error(rel.targets().next().unwrap().span(), "a contract for types is implemented by records, not modules")
                            .with_note("its hooks take `self`: write `record X implements ...` with the hooks as methods"),
                    );
                }
            }
            if matches!(decl.kind(), Kind::Record | Kind::Enum) {
                self.overrides(id, decl);
            }
        }
        let refs: Vec<(crate::driver::span::Span, DefId)> =
            self.typed.type_refs.iter().map(|(s, d)| (*s, *d)).collect();
        for (span, c) in refs {
            let cdecl = self.typed.res.type_parts(module, c);
            if !is_type_contract(cdecl.node())
                || (span.file == cdecl.span().file
                    && cdecl.span().start <= span.start
                    && span.end <= cdecl.span().end)
            {
                continue;
            }
            let in_relation = module
                .iter()
                .filter(|d| d.kind.is_decl())
                .any(|d| implemented(v::DeclParts(d)).any(|t| t.span() == span));
            if !in_relation {
                self.err(
                    Diagnostic::error(
                        span,
                        format!(
                            "`{}` is a contract for types, and can't be used as a type yet",
                            cdecl.name().text()
                        ),
                    )
                    .with_note("call its hooks on a value whose record implements it"),
                );
            }
        }
    }

    fn type_contract_shape(&mut self, decl: v::DeclParts) {
        for m in decl.members().items() {
            if let v::Member::Field(f) = m {
                self.err(
                    Diagnostic::error(
                        f.span(),
                        "a contract for types has only hooks, not constants",
                    )
                    .with_note("a constant would belong to a contract for modules"),
                );
            }
        }
    }

    /// The one compiler-known contract (`Checked`) among
    /// what `implements` names; contracts for types are checked elsewhere.
    pub(crate) fn builtin_relation<'r>(
        &mut self,
        rel: v::Implements<'r>,
        noun: &str,
    ) -> Option<v::TypeExpr<'r>> {
        let mut builtin: Option<v::TypeExpr> = None;
        for target in rel.targets() {
            if self.type_contract_named(target).is_some() {
                continue;
            }
            if let Some(first) = builtin {
                self.err(
                    Diagnostic::error(
                        target.span(),
                        format!("`Checked` is the only contract the compiler provides, so a {noun} can't implement a second one"),
                    )
                    .with_label(first.span(), "already implemented here"),
                );
                continue;
            }
            builtin = Some(target);
        }
        builtin
    }

    /// Each method a record writes for a hook has the hook's signature.
    fn overrides(&mut self, id: DefId, decl: v::DeclParts) {
        let Some(rel) = relation(decl) else {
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
            decl.name().text().into(),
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
                let method = self.typed.res.func_parts(self.tree, f);
                let hook_decl = self.typed.res.func_parts(self.tree, hook.func);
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
                        method.name().span(),
                        format!(
                            "`{}` must have the signature of the hook in `{}`",
                            hook.name,
                            target_name(target)
                        ),
                    )
                    .with_label(hook_decl.name().span(), "the hook")
                    .with_note(format!("the hook is `{}`", shown(&want))),
                );
            }
        }
    }
}

fn target_name(t: v::TypeExpr) -> String {
    type_name(t).unwrap_or_default().to_string()
}
