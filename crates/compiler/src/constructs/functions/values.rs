use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::infer::Infer;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::typed::{Access, CallKind, MemberRef};
use crate::pipeline::sema::types::{Key, Keys, Type, TypeParamId};
use crate::pipeline::tree::{v, Kind, Node, View};

impl Checker<'_> {
    /// Each parameter bound to a contract (`T: Model[K]`) got a type that
    /// implements it with those arguments; reports the ones that didn't.
    pub(crate) fn contract_bounds_hold(
        &mut self,
        inf: &Infer,
        map: &[(TypeParamId, Type)],
        call: v::Expr,
        what: &str,
    ) -> bool {
        let mut ok = true;
        for p in &inf.params {
            let Some((_, t)) = map.iter().find(|(id, _)| *id == p.id) else {
                continue;
            };
            let cs = self.typed.param_contracts.get(&p.id).cloned();
            for (c, cargs) in cs.into_iter().flatten() {
                let want: Vec<Type> = cargs.iter().map(|a| a.subst(map)).collect();
                let args_fit = self.impl_args(t, c).is_none_or(|have| {
                    have.iter()
                        .zip(&want)
                        .all(|(h, w)| h == w || h.is_error() || w.is_error())
                });
                if !self.implements_contract(t, c) || !args_fit {
                    if self.core_bound_habit(call, what, t) {
                        ok = false;
                        continue;
                    }
                    let at = inf
                        .bound
                        .iter()
                        .find(|b| b.id == p.id)
                        .and_then(|b| b.at)
                        .unwrap_or(call.span());
                    self.contract_bound_error(at, t, &p.name, what, c, &want);
                    ok = false;
                }
            }
        }
        ok
    }

    /// A top-level `def` used as a value.
    pub(crate) fn func_value(&mut self, span: Span, f: FuncId, name: &str) -> Type {
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            return Type::Error;
        };
        self.value_type_of(span, &sig, name)
    }

    /// The function type of `sig` used as a value at `span`. The type the
    /// context expects fixes a generic function's type arguments and picks
    /// which defaults the value takes as `Option` parameters.
    fn value_type_of(&mut self, span: Span, sig: &FuncSig, name: &str) -> Type {
        let want = match self.cur_hint.clone() {
            Some(h) => match h.without_none() {
                t @ Type::Fn { .. } => Some(t.clone()),
                _ => None,
            },
            None => None,
        };
        let want = want
            .filter(|w| matches!(w, Type::Fn { params, .. } if params.len() == sig.params.len()));
        let mut sig = sig.clone();
        if !sig.tparams.is_empty() {
            let mut inf = Infer::new(sig.tparams.clone());
            if let Some(Type::Fn { params, ret, .. }) = &want {
                for (p, h) in sig.params.iter().zip(params) {
                    let _ = inf.unify(&p.ty, h, span);
                }
                let _ = inf.unify(&sig.ret, ret, span);
            }
            let at = Node::leaf(Kind::ErrorExpr, "", span);
            let Some(targs) = self.finish_infer(inf, v::Expr::of(&at), name) else {
                return Type::Error;
            };
            let map: Vec<(TypeParamId, Type)> = sig
                .tparams
                .iter()
                .zip(&targs)
                .map(|(p, t)| (p.id, t.clone()))
                .collect();
            for p in &mut sig.params {
                p.ty = p.ty.subst(&map);
            }
            sig.ret = sig.ret.subst(&map);
            sig.raises = sig.raises.iter().map(|t| t.subst(&map)).collect();
            self.typed.instances.insert(span, targs);
        }
        let mut keys = Vec::new();
        for (i, p) in sig.params.iter().enumerate() {
            let has = p
                .span
                .is_some_and(|s| self.typed.param_defaults.contains_key(&s));
            let wanted = match &want {
                Some(Type::Fn { keys, .. }) => keys.default_at(i),
                _ => has,
            };
            if wanted && !has {
                self.err(Diagnostic::error(
                    span,
                    format!("`{name}` has no default for `{}`", p.name),
                ));
            }
            keys.push(Key {
                name: Some(p.name.clone()),
                default: wanted && has && !sig.lends,
            });
        }
        let params: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
        Type::func(params, sig.ret.clone(), sig.raises.clone())
            .with_lends(sig.lends)
            .with_keys(std::sync::Arc::new(Keys(keys)))
    }

    /// `T.hook` as a function value, where `T` is a type parameter bound to
    /// a contract that declares `hook`. `None` when `base` isn't one.
    pub(crate) fn bound_hook_value(
        &mut self,
        e: v::Expr,
        base: v::Expr,
        name: v::Name,
    ) -> Option<Type> {
        let v::Expr::Name(tn) = strip_parens(base) else {
            return None;
        };
        if self.typed.res.uses.contains_key(&strip_parens(base).span()) {
            return None;
        }
        let (_, param) = self.tparams.iter().rev().find(|(n, _)| n == tn.text())?;
        let param = param.clone();
        let Type::Param(pid, pname) = &param else {
            return None;
        };
        let n = name.text();
        let (cid, cargs, hook) = self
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
                    .find(|h| h.name == n)?;
                Some((*c, cargs.clone(), h.func))
            })?;
        self.typed.expr_types.insert(base.span(), Type::Error);
        let sig = self.typed.sigs[hook.0 as usize].clone()?;
        if sig.params.iter().any(|p| {
            p.span
                .is_some_and(|s| self.typed.param_defaults.contains_key(&s))
        }) {
            self.err(
                Diagnostic::error(
                    e.span(),
                    format!(
                        "`{pname}.{n}` has default arguments, so it can't be used as a value yet"
                    ),
                )
                .with_note(format!("wrap it in a lambda: `fn(x) => {pname}.{n}(x)`")),
            );
            return Some(Type::Error);
        }
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Func(hook));
        let cmap = self.typed.types[cid.0 as usize].instance(&cargs);
        let selfish = sig.params.first().is_some_and(|p| p.name == "self");
        let params: Vec<Type> = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if i == 0 && selfish {
                    param.clone()
                } else {
                    p.ty.subst(&cmap).replace_named(cid, &param)
                }
            })
            .collect();
        let ret = sig.ret.subst(&cmap).replace_named(cid, &param);
        self.typed.calls.insert(
            e.span(),
            CallKind::BoundHook {
                hook,
                contract: cid,
                args: cargs,
                tparam: pname.to_string(),
                receiver: false,
            },
        );
        Some(Type::func(params, ret, sig.raises.clone()))
    }

    /// `Record.method` as a function value: the method with the record as
    /// its first parameter. Returns `None` when `base` isn't a record type
    /// naming a method (the caller goes on as for an ordinary field).
    pub(crate) fn method_value(
        &mut self,
        e: v::Expr,
        base: v::Expr,
        name: v::Name,
    ) -> Option<Type> {
        let sb = strip_parens(base);
        if !matches!(sb, v::Expr::Name(_)) {
            return None;
        }
        let Some(Res::Type(id)) = self.typed.res.uses.get(&sb.span()).copied() else {
            return None;
        };
        self.typed.any_record(id)?;
        let f = self.typed.member_func(id, name.text())?;
        let decl = self.typed.res.func_parts(self.tree, f);
        if decl.kind() == Kind::Property {
            return None;
        }
        self.typed.expr_types.insert(base.span(), Type::Error);
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Func(f));
        if decl.private().is_some() && !self.in_file_of(id, name.span()) {
            self.private_member(id, name, "method");
        }
        let tname = self.typed.types[id.0 as usize].name.clone();
        if !self.typed.types[id.0 as usize].params.is_empty() {
            self.err(
                Diagnostic::error(
                    e.span(),
                    format!("methods of the generic record `{tname}` can't be used as values yet"),
                )
                .with_note(format!(
                    "wrap it in a lambda: `fn(x) => x.{}(...)`",
                    name.text()
                )),
            );
            return Some(Type::Error);
        }
        let sig = self.typed.sigs[f.0 as usize].clone()?;
        self.typed.accesses.insert(e.span(), Access::Method(f));
        Some(self.value_type_of(e.span(), &sig, name.text()))
    }

    /// A call through a function value of type `ft` (a `Type::Fn`).
    pub(crate) fn call_value(
        &mut self,
        call: v::Expr,
        func: v::Expr,
        ft: Type,
        args: &[v::Arg],
    ) -> Type {
        let Type::Fn {
            params,
            ret,
            raises,
            keys,
            ..
        } = &ft
        else {
            unreachable!("call_value takes a function type")
        };
        let callee = self.short(func, "this function");
        let n = params.len();
        let mut slots: Vec<Option<usize>> = vec![None; n];
        let mut ok = true;
        for (ai, a) in args.iter().enumerate() {
            let slot = match a.name() {
                None => (ai < n).then_some(ai),
                Some(kw) => match (0..n).find(|&i| keys.name_at(i) == Some(kw.text())) {
                    Some(i) => Some(i),
                    None => {
                        let d = if keys.name_at(0).is_none() && n > 0 {
                            Diagnostic::error(
                                kw.span(),
                                "this function type has no parameter names",
                            )
                            .with_note(format!(
                                "`{callee}` is a `{ft}`; name the parameters in its type, as in `fn(x: int) -> int`, to call it with keywords"
                            ))
                        } else {
                            Diagnostic::error(
                                kw.span(),
                                format!("`{callee}` has no parameter named `{}`", kw.text()),
                            )
                            .with_note(format!("`{callee}` is a `{ft}`"))
                        };
                        self.err(d);
                        ok = false;
                        None
                    }
                },
            };
            match slot {
                Some(i) if slots[i].is_none() => slots[i] = Some(ai),
                Some(i) => {
                    let what = keys.name_at(i).unwrap_or("this parameter");
                    self.err(Diagnostic::error(
                        a.span(),
                        format!("`{what}` is given twice"),
                    ));
                    ok = false;
                }
                None => {}
            }
        }
        let missing: Vec<usize> = (0..n)
            .filter(|&i| slots[i].is_none() && !keys.default_at(i))
            .collect();
        if ok && args.len() > n {
            let at = args[n].span();
            self.err(
                Diagnostic::error(
                    at,
                    format!(
                        "`{callee}` takes {n} argument{}, but {} {} given",
                        if n == 1 { "" } else { "s" },
                        args.len(),
                        if args.len() == 1 { "was" } else { "were" }
                    ),
                )
                .with_note(format!("`{callee}` is a `{ft}`")),
            );
            ok = false;
        } else if ok && !missing.is_empty() {
            let names: Vec<String> = missing
                .iter()
                .map(|&i| {
                    keys.name_at(i)
                        .map_or(format!("#{}", i + 1), |k| format!("`{k}`"))
                })
                .collect();
            self.err(
                Diagnostic::error(
                    call.span(),
                    format!(
                        "`{callee}` takes {n} argument{}, but {} {} given",
                        if n == 1 { "" } else { "s" },
                        args.len(),
                        if args.len() == 1 { "was" } else { "were" }
                    ),
                )
                .with_note(format!(
                    "missing {}; `{callee}` is a `{ft}`",
                    names.join(", ")
                )),
            );
            ok = false;
        }
        for (ai, a) in args.iter().enumerate() {
            match slots.iter().position(|s| *s == Some(ai)) {
                Some(i) => self.check(
                    a.value(),
                    &params[i],
                    &Ctx::ValueArg {
                        callee: &callee,
                        index: i + 1,
                    },
                ),
                None => {
                    self.synth_with(a.value(), Type::Error);
                }
            }
        }
        if !ok {
            return (**ret).clone();
        }
        self.typed.value_args.insert(call.span(), slots);
        self.typed.calls.insert(call.span(), CallKind::FnValue);
        self.call_raises(call, func, raises.clone(), true);
        (**ret).clone()
    }

    /// A call whose callee has type `t`: a function value is called, an
    /// optional one needs a check first, anything else isn't a function.
    pub(crate) fn call_typed(
        &mut self,
        call: v::Expr,
        func: v::Expr,
        t: Type,
        args: &[v::Arg],
        not_fn: impl FnOnce(&Self) -> String,
    ) -> Type {
        match &t {
            Type::Fn { .. } => self.call_value(call, func, t, args),
            Type::Error => {
                self.synth_args(args);
                Type::Error
            }
            Type::Optional(inner) if matches!(**inner, Type::Fn { .. }) => {
                self.might_be_none(func, &t);
                self.synth_args(args);
                Type::Error
            }
            _ => {
                let msg = not_fn(self);
                self.err(Diagnostic::error(func.span(), msg));
                self.synth_args(args);
                Type::Error
            }
        }
    }
}
