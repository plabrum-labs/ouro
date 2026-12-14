//! Contracts and their implementations: building [`ContractInfo`] and
//! [`ImplInfo`], hook signatures, conformance checks, and hook calls.
//!
//! A `module X implements C[Arg]` or `posting X(Source)` is checked against
//! the contract: every required hook and constant is present, each hook's
//! signature matches the contract's after substituting the type arguments,
//! and no hook or constant is declared that the contract doesn't have.
//! Errors point at the implementation's declaration or at the hook. A
//! `posting` hook may leave its annotations out; they are the contract's.

use crate::pipeline::tree::{v, Kind};
use std::collections::HashMap;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;

use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::*;
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::{subst_raises, DefId, Type};

/// `def name(a: A, b: B) -> R`, for notes.
fn hook_text(name: &str, params: &[ParamSig], ret: &Type) -> String {
    let ps: Vec<String> = params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.ty))
        .collect();
    format!("def {name}({}) -> {ret}", ps.join(", "))
}

impl Checker<'_> {
    /// The constants and hooks of `contract` declaration `decl`.
    pub(crate) fn contract_info(
        &mut self,
        decl: v::DeclParts,
        index: usize,
        members: &HashMap<(usize, usize), FuncId>,
    ) -> ContractInfo {
        let mut info = ContractInfo::default();
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for (m, member) in decl.members().items().enumerate() {
            let Some(name) = member_name(member) else {
                continue;
            };
            if let Some(&first) = seen.get(name.text()) {
                self.err(
                    Diagnostic::error(
                        name.span(),
                        format!("`{}` is already declared in `{}`", name, decl.name().text()),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(name.text(), name.span());
            match member {
                v::Member::Field(f) => {
                    let ty = self.lower(f.ty(), false);
                    if let Some(default) = f.default() {
                        self.err(
                            Diagnostic::error(
                                default.span(),
                                "a contract constant has no value of its own",
                            )
                            .with_note("each implementation supplies it, as in `id = \"...\"`"),
                        );
                    }
                    info.consts.push(ConstInfo {
                        name: f.name().text().to_string(),
                        span: f.name().span(),
                        ty,
                    });
                }
                v::Member::Decl(d) => {
                    if let Some(&f) = members.get(&(index, m)) {
                        info.hooks.push(HookInfo {
                            name: d.parts().name().text().to_string(),
                            func: f,
                            required: d.parts().body().is_none(),
                        });
                    }
                }
                v::Member::Const(_) | v::Member::Hole(_) => {}
            }
        }
        info
    }

    /// What `module X implements C[A]` / `posting X(S)` declares: the
    /// contract it implements, its hooks and its constants.
    pub(crate) fn impl_info(
        &mut self,
        decl: v::DeclParts,
        index: usize,
        members: &HashMap<(usize, usize), FuncId>,
    ) -> ImplInfo {
        let posting = decl.kind() == Kind::Posting;
        let mut info = ImplInfo {
            posting,
            ..ImplInfo::default()
        };
        let quiet = decl.broken().is_some();
        if decl.kind() == Kind::Impl {
            info.target = Some(match decl.value() {
                Some(v) => self.lower(v, quiet),
                None => Type::Error,
            });
        }
        let ty = if posting {
            let m = self.typed.res.module_of_file(decl.name().span().file);
            match self.typed.res.scopes[m].posting {
                None => {
                    if !quiet {
                        self.err(
                            Diagnostic::error(
                                head_span(decl),
                                "`posting` isn't available in this file",
                            )
                            .with_note("import it first: `from ledger import posting`"),
                        );
                    }
                    Type::Error
                }
                Some(cid) => {
                    let source = match decl.value() {
                        Some(v) => self.lower(v, quiet),
                        None => Type::Error,
                    };
                    let nparams = self.typed.types[cid.0 as usize].params.len();
                    if source.is_error() {
                        Type::Error
                    } else if nparams != 1 {
                        let c = &self.typed.types[cid.0 as usize];
                        let msg = format!(
                            "`{}` must take exactly one type parameter (the source type) to be used by `posting`",
                            c.name
                        );
                        let span = c.span;
                        self.err(
                            Diagnostic::error(head_span(decl), msg)
                                .with_label(span, "the contract is declared here"),
                        );
                        Type::Error
                    } else {
                        let c = &self.typed.types[cid.0 as usize];
                        Type::Named(cid, c.name.as_str().into(), vec![source])
                    }
                }
            }
        } else {
            match implemented(decl).next() {
                Some(target) if decl.kind() == Kind::Impl => {
                    match self.type_contract_named(target) {
                        Some(c) => {
                            let args = self.contract_args(target, c);
                            self.contract_type(c, &args)
                        }
                        None => self.lower(target, quiet),
                    }
                }
                Some(target) => self.lower(target, quiet),
                None => Type::Error,
            }
        };
        match ty {
            Type::Named(id, _, args)
                if decl.kind() == Kind::Impl
                    && !crate::constructs::macros::unroll::is_type_contract_node(
                        self.typed.res.type_node(self.tree, id),
                    ) =>
            {
                let _ = args;
                if !quiet {
                    let name = self.typed.types[id.0 as usize].name.clone();
                    self.err(
                        Diagnostic::error(
                            implemented(decl)
                                .next()
                                .map_or(decl.name().span(), |t| t.span()),
                            format!("`{name}` is not a contract for types"),
                        )
                        .with_note("a contract for types has a hook that takes `self`"),
                    );
                }
            }
            Type::Named(id, _, args) if self.typed.contract(id).is_some() => {
                info.contract = Some(id);
                info.args = args;
            }
            Type::Error => {}
            other => {
                if !quiet {
                    let span = implemented(decl)
                        .next()
                        .map_or(decl.name().span(), |t| t.span());
                    self.err(
                        Diagnostic::error(span, format!("`{other}` is not a contract"))
                            .with_note("`module ... implements` takes a `contract`"),
                    );
                }
            }
        }
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for (m, member) in decl.members().items().enumerate() {
            let Some(name) = member_name(member) else {
                continue;
            };
            if let Some(&first) = seen.get(name.text()) {
                self.err(
                    Diagnostic::error(
                        name.span(),
                        format!("`{}` is already declared in `{}`", name, decl.name().text()),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(name.text(), name.span());
            match member {
                v::Member::Decl(_) => {
                    if let Some(&f) = members.get(&(index, m)) {
                        info.funcs.push((name.text().to_string(), f));
                    }
                }
                v::Member::Const(_) => info.consts.push((name.text().to_string(), m)),
                v::Member::Hole(_) => {}
                v::Member::Field(f) => self.err(Diagnostic::error(
                    f.span(),
                    "a constant is written `id = \"...\"`, without a type",
                )),
            }
        }
        let _ = index;
        info
    }

    /// The signature of a hook: a hook declared in a contract, or one
    /// defined by an implementation (whose annotations, if any, must match
    /// the contract's).
    pub(crate) fn hook_signature(&mut self, i: usize, owner: DefId) -> Option<FuncSig> {
        let module = self.tree;
        let f = FuncId(i as u32);
        let decl = self.typed.res.func_parts(module, f);
        let quiet = decl.broken().is_some();
        let mut ok = !quiet;
        if decl.tparams().items().next().is_some() {
            self.err(Diagnostic::error(
                decl.name().span(),
                "a hook can't have type parameters of its own",
            ));
            ok = false;
        }
        let in_contract = self.typed.contract(owner).is_some();
        let mut params: Vec<ParamSig> = Vec::new();
        let ret;
        let mut tparams = Vec::new();
        let raises_out: (Vec<Type>, Vec<Span>, Option<Span>, bool);
        if in_contract {
            tparams = self.typed.types[owner.0 as usize].params.clone();
            let mark = self.tparams.len();
            self.push_tparams(&tparams);
            let for_types = crate::constructs::macros::unroll::is_type_contract_node(
                self.typed.res.type_node(self.tree, owner),
            );
            if for_types {
                let me = self.named_type(owner);
                self.tparams.push(("Self".into(), me));
            }
            for p in crate::pipeline::tree::params(decl).unwrap_or_default() {
                let ty = match p.ty() {
                    Some(t) => self.lower(t, quiet),
                    None => Type::Error,
                };
                params.push(ParamSig {
                    name: p.name(),
                    span: Some(p.name_span()),
                    ty,
                });
            }
            ret = match decl.ret() {
                Some(t) => self.lower(t, quiet),
                None => Type::Error,
            };
            let (r, sp, whole) = self.hook_raises(decl, quiet);
            raises_out = (r, sp, whole, false);
            self.tparams.truncate(mark);
        } else {
            let imp = self.typed.imp(owner).cloned().unwrap_or_default();
            if imp.target.is_some() {
                tparams = self.typed.types[owner.0 as usize].params.clone();
            }
            let hook = imp.contract.and_then(|c| {
                let h = self
                    .typed
                    .contract(c)?
                    .hooks
                    .iter()
                    .find(|h| h.name == decl.name().text())?;
                Some((c, h.func))
            });
            let Some((cid, hook_func)) = hook else {
                // No such hook in the contract (or no contract): the hook
                // is checked from its own annotations.
                if let Some(c) = imp.contract {
                    if !quiet {
                        let cty = self.contract_type(c, &imp.args);
                        let names: Vec<&str> = self
                            .typed
                            .contract(c)
                            .map(|c| c.hooks.iter().map(|h| h.name.as_str()).collect())
                            .unwrap_or_default();
                        let mut d = Diagnostic::error(
                            decl.name().span(),
                            format!("`{cty}` has no hook `{}`", decl.name().text()),
                        )
                        .with_note(
                            "an implementation can only define the hooks its contract declares",
                        );
                        if let Some(s) = did_you_mean(decl.name().text(), names.iter().copied()) {
                            d = d.with_note(format!("did you mean `{s}`?"));
                        }
                        self.err(d);
                    }
                    ok = false;
                }
                for p in crate::pipeline::tree::params(decl).unwrap_or_default() {
                    let ty = match p.ty() {
                        Some(t) => self.lower(t, true),
                        None => Type::Error,
                    };
                    params.push(ParamSig {
                        name: p.name(),
                        span: Some(p.name_span()),
                        ty,
                    });
                }
                ret = match decl.ret() {
                    Some(t) => self.lower(t, true),
                    None => Type::Error,
                };
                self.set_param_types(decl, &params);
                let (raises, raises_spans, raises_span) = self.hook_raises(decl, quiet);
                return ok.then_some(FuncSig {
                    params,
                    ret,
                    lends: false,
                    tparams,
                    raises,
                    raises_spans,
                    raises_span,
                    raises_inherited: false,
                });
            };
            let hsig = self.typed.sigs[hook_func.0 as usize].clone()?;
            let map = self.typed.types[cid.0 as usize].instance(&imp.args);
            let me = |t: Type| match &imp.target {
                Some(target) => t.replace_named(cid, target),
                None => t,
            };
            let want_params: Vec<ParamSig> = hsig
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| ParamSig {
                    name: p.name.clone(),
                    span: p.span,
                    ty: match &imp.target {
                        Some(target) if i == 0 && p.name == "self" => target.clone(),
                        _ => me(p.ty.subst(&map)),
                    },
                })
                .collect();
            let want_ret = me(hsig.ret.subst(&map));
            let cty = self.contract_type(cid, &imp.args);
            let declared = hook_text(decl.name().text(), &want_params, &want_ret);
            let given = crate::pipeline::tree::params(decl).unwrap_or_default();
            if given.len() != want_params.len() {
                if !quiet {
                    let n = want_params.len();
                    self.err(
                        Diagnostic::error(
                            decl.name().span(),
                            format!(
                                "`{}` takes {n} parameter{} in `{cty}`, but this one takes {}",
                                decl.name().text(),
                                if n == 1 { "" } else { "s" },
                                given.len()
                            ),
                        )
                        .with_note(format!("the contract declares `{declared}`")),
                    );
                }
                return None;
            }
            for (p, want) in given.iter().zip(&want_params) {
                if let Some(t) = p.ty() {
                    let found = self.lower(t, quiet);
                    if !found.is_error() && !want.ty.is_error() && found != want.ty {
                        self.err(
                            Diagnostic::error(
                                t.span(),
                                format!("expected `{}` here, found `{found}`", want.ty),
                            )
                            .with_primary_label(format!("`{cty}` needs `{}`", want.ty))
                            .with_note(format!("the contract declares `{declared}`")),
                        );
                        ok = false;
                    }
                }
                params.push(ParamSig {
                    name: p.name(),
                    span: Some(p.name_span()),
                    ty: want.ty.clone(),
                });
            }
            if let Some(t) = decl.ret() {
                let found = self.lower(t, quiet);
                if !found.is_error() && !want_ret.is_error() && found != want_ret {
                    self.err(
                        Diagnostic::error(
                            t.span(),
                            format!("expected `{want_ret}` here, found `{found}`"),
                        )
                        .with_primary_label(format!("`{cty}` needs `{want_ret}`"))
                        .with_note(format!("the contract declares `{declared}`")),
                    );
                    ok = false;
                }
            }
            ret = want_ret;
            raises_out = if decl.ret().is_none() {
                (subst_raises(&hsig.raises, &map), Vec::new(), None, true)
            } else {
                let (r, sp, whole) = self.hook_raises(decl, quiet);
                self.check_hook_raises(&cty, decl, hook_func, &map, &r, &sp);
                (r, sp, whole, false)
            };
        }
        self.set_param_types(decl, &params);
        // Posting hooks that left the return type out take the contract's
        // `raises`; otherwise it is as written, within the contract's.
        let (raises, raises_spans, raises_span, raises_inherited) = raises_out;
        ok.then_some(FuncSig {
            params,
            ret,
            lends: false,
            tparams,
            raises,
            raises_spans,
            raises_span,
            raises_inherited,
        })
    }

    pub(crate) fn set_param_types(&mut self, decl: v::DeclParts, params: &[ParamSig]) {
        for (p, sig) in crate::pipeline::tree::params(decl)
            .unwrap_or_default()
            .into_iter()
            .zip(params)
        {
            if let Some(&id) = self.typed.res.bindings.get(&p.name_span()) {
                self.typed.local_types[id.0 as usize] = sig.ty.clone();
            }
        }
    }

    /// `C[A, B]` as a type.
    pub(crate) fn contract_type(&self, c: DefId, args: &[Type]) -> Type {
        Type::Named(
            c,
            self.typed.types[c.0 as usize].name.as_str().into(),
            args.to_vec(),
        )
    }

    /// The conformance checks of every implementation: constants and
    /// missing hooks. (Hook signatures were checked with the signatures.)
    pub(crate) fn contracts(&mut self) {
        for i in 0..self.typed.types.len() {
            if self.typed.imp(DefId(i as u32)).is_some() {
                self.check_impl(DefId(i as u32));
            }
        }
    }

    pub(crate) fn check_impl(&mut self, id: DefId) {
        let module = self.tree;
        let decl = self.typed.res.type_parts(module, id);
        let imp = self.typed.imp(id).cloned().expect("an implementation");
        let Some(cid) = imp.contract else { return };
        if decl.broken().is_some() {
            return;
        }
        let cinfo = self.typed.contract(cid).cloned().expect("a contract");
        let cty = self.contract_type(cid, &imp.args);
        let map = self.typed.types[cid.0 as usize].instance(&imp.args);
        let what = if imp.posting { "posting" } else { "module" };
        let me = decl.name().text();
        let called = if let Some(target) = &imp.target {
            format!("`{target} implements {cty}`")
        } else {
            format!("`{what} {me}`")
        };
        if imp.target.is_some() {
            self.check_coherence(id);
        }

        // Constants.
        for c in &cinfo.consts {
            let ty = c.ty.subst(&map);
            let Some(&(_, m)) = imp.consts.iter().find(|(n, _)| *n == c.name) else {
                let d = if imp.posting && c.name == "id" {
                    Diagnostic::error(
                        decl.name().span(),
                        format!("`posting {me}` needs an explicit `id`"),
                    )
                    .with_note("write `id = \"...\"` in the body; the rule's ledger identity stays the same if the name changes")
                } else {
                    Diagnostic::error(
                        decl.name().span(),
                        format!("`{what} {me}` doesn't define the constant `{}`", c.name),
                    )
                    .with_note(format!(
                        "`{cty}` requires `{}: {ty}`; write `{} = ...`",
                        c.name, c.name
                    ))
                };
                self.err(d);
                continue;
            };
            let Some(v::Member::Const(cn)) = decl.members().items().nth(m) else {
                continue;
            };
            if imp.posting && c.name == "id" {
                if !matches!(cn.value(), v::Expr::Str(_) | v::Expr::ErrorExpr(_)) {
                    self.err(
                        Diagnostic::error(
                            cn.value().span(),
                            "the `id` of a `posting` must be a string literal",
                        )
                        .with_note("a literal keeps the rule's identity stable and searchable"),
                    );
                    continue;
                }
            } else if !is_constant(cn.value()) && !matches!(cn.value(), v::Expr::ErrorExpr(_)) {
                self.err(
                    Diagnostic::error(
                        cn.value().span(),
                        "a contract constant must be a literal or `None`",
                    )
                    .with_note("compute other values in a hook"),
                );
                continue;
            }
            self.narrow.clear();
            self.func = None;
            self.check(cn.value(), &ty, &Ctx::Annotation(c.span));
        }
        for (name, m) in &imp.consts {
            if !cinfo.consts.iter().any(|c| c.name == *name) {
                let Some(v::Member::Const(cn)) = decl.members().items().nth(*m) else {
                    continue;
                };
                let mut d = Diagnostic::error(
                    cn.name().span(),
                    format!("`{cty}` has no constant `{name}`"),
                );
                if let Some(s) = did_you_mean(name, cinfo.consts.iter().map(|c| c.name.as_str())) {
                    d = d.with_note(format!("did you mean `{s}`?"));
                }
                self.err(d);
            }
        }

        // Missing hooks.
        for h in &cinfo.hooks {
            if h.required && !imp.funcs.iter().any(|(n, _)| *n == h.name) {
                let hsig = self.typed.sigs[h.func.0 as usize].clone();
                let note = match hsig {
                    Some(s) => {
                        let params: Vec<ParamSig> = s
                            .params
                            .iter()
                            .map(|p| ParamSig {
                                name: p.name.clone(),
                                span: p.span,
                                ty: p.ty.subst(&map),
                            })
                            .collect();
                        format!(
                            "`{cty}` requires `{}`",
                            hook_text(&h.name, &params, &s.ret.subst(&map))
                        )
                    }
                    None => format!("`{cty}` requires the hook `{}`", h.name),
                };
                self.err(
                    Diagnostic::error(
                        decl.name().span(),
                        format!("{called} is missing the hook `{}`", h.name),
                    )
                    .with_note(note),
                );
            }
        }

        if imp.posting {
            self.check_descriptor(id);
        }
    }

    /// The `PostingDescriptor[S]` record that a `posting`'s `descriptor`
    /// is built from: declared next to the `PostingRule` contract, with the
    /// fields `id: str` and `rule: PostingRule[S]`. Reports a problem once,
    /// at the posting, and returns the record and the descriptor's type.
    pub(crate) fn descriptor_type(&mut self, imp_id: DefId) -> Option<(DefId, Type)> {
        let imp = self.typed.imp(imp_id)?.clone();
        let cid = imp.contract?;
        let m = self.typed.res.type_module(cid);
        let Some(Item::Type(did)) = self.typed.res.scopes[m]
            .own
            .get("PostingDescriptor")
            .copied()
        else {
            return None;
        };
        let info = &self.typed.types[did.0 as usize];
        let TypeKind::Record(r) = &info.kind else {
            return None;
        };
        let shaped = info.params.len() == 1
            && r.fields.len() == 2
            && r.fields[0].name == "id"
            && r.fields[0].ty == Type::Str
            && r.fields[1].name == "rule"
            && r.fields[1].ty
                == Type::Named(
                    cid,
                    self.typed.types[cid.0 as usize].name.as_str().into(),
                    vec![Type::Param(
                        info.params[0].id,
                        info.params[0].name.as_str().into(),
                    )],
                );
        if !shaped {
            return None;
        }
        Some((
            did,
            Type::Named(did, info.name.as_str().into(), imp.args.clone()),
        ))
    }

    pub(crate) fn check_descriptor(&mut self, imp_id: DefId) {
        if self.descriptor_type(imp_id).is_some() {
            return;
        }
        let decl = self.typed.res.type_parts(self.tree, imp_id);
        self.err(
            Diagnostic::error(
                head_span(decl),
                "`posting` needs a `PostingDescriptor` record next to the `PostingRule` contract",
            )
            .with_note("declare `record PostingDescriptor[S]` with the fields `id: str` and `rule: PostingRule[S]`"),
        );
    }

    /// The implementation a name or qualified name refers to (`X` in
    /// `X.hook(...)`).
    pub(crate) fn impl_name(&self, e: v::Expr) -> Option<DefId> {
        let e = strip_parens(e);
        if !matches!(e, v::Expr::Name(_) | v::Expr::Attr(_)) {
            return None;
        }
        match self.typed.res.uses.get(&e.span()) {
            Some(Res::Type(id)) if self.typed.imp(*id).is_some() => Some(*id),
            _ => None,
        }
    }

    /// `rule.hook(args)`, `X.hook(args)` and `Self.hook(args)`: a call of
    /// hook `name` of contract `cid` on a value of type `cid[targs]`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hook_call(
        &mut self,
        call: v::Expr,
        base: v::Expr,
        name: v::Name,
        args: &[v::Arg],
        cid: DefId,
        targs: &[Type],
    ) -> Type {
        let n = &name.text();
        let cinfo = self.typed.contract(cid).cloned().expect("a contract");
        let cty = self.contract_type(cid, targs);
        let Some(hook) = cinfo.hooks.iter().find(|h| h.name == *n) else {
            if cinfo.consts.iter().any(|c| c.name == *n) {
                let b = self.short(base, "rule");
                self.err(Diagnostic::error(
                    name.span(),
                    format!("`{n}` is a constant of `{cty}`, not a hook; read it without parentheses: `{b}.{n}`"),
                ));
            } else {
                let mut d = Diagnostic::error(name.span(), format!("`{cty}` has no hook `{n}`"));
                let cands = cinfo
                    .hooks
                    .iter()
                    .map(|h| h.name.as_str())
                    .chain(cinfo.consts.iter().map(|c| c.name.as_str()));
                if let Some(s) = did_you_mean(n, cands) {
                    d = d.with_note(format!("did you mean `{s}`?"));
                }
                self.err(d);
            }
            self.synth_args(args);
            return Type::Error;
        };
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Func(hook.func));
        // `X.hook(...)` where `X` defines the hook: a direct call.
        if let Some(imp_id) = self.impl_name(base) {
            let own = self
                .typed
                .imp(imp_id)
                .and_then(|i| i.funcs.iter().find(|(h, _)| h == n))
                .map(|&(_, f)| f);
            if let Some(f) = own {
                let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
                    self.synth_args(args);
                    return Type::Error;
                };
                self.typed.calls.insert(call.span(), CallKind::ImplHook(f));
                self.typed
                    .member_refs
                    .insert(name.span(), MemberRef::Func(f));
                let decl = self.typed.res.func_parts(self.tree, f);
                let fname = format!("{}.{n}", self.typed.types[imp_id.0 as usize].name);
                self.args(
                    call,
                    &fname,
                    Some(decl.name().span()),
                    &sig.params,
                    args,
                    &mut None,
                );
                return sig.ret;
            }
        }
        let Some(sig) = self.typed.sigs[hook.func.0 as usize].clone() else {
            self.synth_args(args);
            return Type::Error;
        };
        let map = self.typed.types[cid.0 as usize].instance(targs);
        let params: Vec<ParamSig> = sig
            .params
            .iter()
            .map(|p| ParamSig {
                name: p.name.clone(),
                span: p.span,
                ty: p.ty.subst(&map),
            })
            .collect();
        self.typed.calls.insert(call.span(), CallKind::Hook);
        self.hook_maps.insert(call.span(), map.clone());
        let decl = self.typed.res.func_parts(self.tree, hook.func);
        let b = self.short(base, "rule");
        let fname = format!("{b}.{n}");
        self.args(
            call,
            &fname,
            Some(decl.name().span()),
            &params,
            args,
            &mut None,
        );
        sig.ret.subst(&map)
    }

    /// `rule.id`, `X.id` or `Self.id`: a constant of a contract.
    pub(crate) fn contract_field(
        &mut self,
        e: v::Expr,
        base: v::Expr,
        name: v::Name,
        cid: DefId,
        targs: &[Type],
    ) -> Type {
        let n = &name.text();
        let cinfo = self.typed.contract(cid).cloned().expect("a contract");
        let cty = self.contract_type(cid, targs);
        if let Some(i) = cinfo.consts.iter().position(|c| c.name == *n) {
            let map = self.typed.types[cid.0 as usize].instance(targs);
            self.typed
                .accesses
                .insert(e.span(), Access::ContractConst(cid, i));
            return cinfo.consts[i].ty.subst(&map);
        }
        if cinfo.hooks.iter().any(|h| h.name == *n) {
            let b = self.short(base, "rule");
            self.err(
                Diagnostic::error(
                    name.span(),
                    format!("`{n}` is a hook; call it with `{b}.{n}(...)`"),
                )
                .with_note("hooks can't be used as values yet"),
            );
            return Type::Error;
        }
        let mut d = Diagnostic::error(name.span(), format!("`{cty}` has no constant `{n}`"));
        let cands = cinfo
            .consts
            .iter()
            .map(|c| c.name.as_str())
            .chain(cinfo.hooks.iter().map(|h| h.name.as_str()));
        if let Some(s) = did_you_mean(n, cands) {
            d = d.with_note(format!("did you mean `{s}`?"));
        }
        self.err(d);
        Type::Error
    }
}
