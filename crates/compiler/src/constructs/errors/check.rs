//! Checking `raise`, `try`/`except` and `except` patterns.

use super::raises::*;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::exhaust::{TPat, TPatKind, P};
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::sema::{exhaust, flow};
use crate::pipeline::tree::v;
use std::collections::HashMap;

impl Checker<'_> {
    pub(crate) fn raise_stmt(&mut self, stmt: v::Stmt, value: Option<v::Expr>) {
        match value {
            Some(e) => {
                let t = self.synth(e);
                if t.is_error() {
                    return;
                }
                match self.error_type_of(&t) {
                    Ok(id) => {
                        self.note_error(&id);
                        self.typed.raises_at.insert(stmt.span(), id.clone());
                        self.raise_out(vec![Raised {
                            ty: id,
                            site: stmt.span(),
                            callee: None,
                            partial: None,
                        }]);
                    }
                    Err(why) => self.not_an_error(e.span(), &t, why),
                }
            }
            None => match self.handlers.last() {
                Some(Some(types)) => {
                    let items = types
                        .iter()
                        .map(|ty| Raised {
                            ty: ty.clone(),
                            site: stmt.span(),
                            callee: None,
                            partial: None,
                        })
                        .collect();
                    self.raise_out(items);
                }
                _ => {
                    self.err(
                        Diagnostic::error(
                            stmt.span(),
                            "a bare `raise` only works inside an `except` block",
                        )
                        .with_note("it raises the error being handled again; elsewhere, write `raise <error>`"),
                    );
                }
            },
        }
    }

    // ----- try / except ---------------------------------------------------

    pub(crate) fn line_of(&self, span: Span) -> usize {
        let src = (self.srcs)(span.file);
        1 + src[..span.start.min(src.len())].matches('\n').count()
    }

    pub(crate) fn try_stmt(&mut self, stmt: v::Stmt, body: v::Block, arms: &[v::ExceptArm]) {
        let before = self.diags.len();
        self.frames.push(Vec::new());
        self.block(body);
        let raised = self.frames.pop().unwrap_or_default();
        let mut rtypes: Vec<Type> = Vec::new();
        for r in &raised {
            if !rtypes.contains(&r.ty) {
                rtypes.push(r.ty.clone());
            }
        }
        if rtypes.is_empty() {
            // An unknown name in the body may be the call that would raise.
            let unknown = self.typed.res.unknown.iter().any(|u| {
                u.file == body.span().file
                    && body.span().start <= u.start
                    && u.end <= body.span().end
            });
            if !self.damaged && !unknown && self.diags.len() == before {
                self.err(
                    Diagnostic::error(
                        Span::new(stmt.span().file, stmt.span().start, stmt.span().start + 3),
                        "nothing in this `try` can raise",
                    )
                    .with_primary_label("no call or `raise` in this block can fail")
                    .with_note("remove the `try`"),
                );
            }
            for arm in arms {
                if let Some(g) = arm.guard() {
                    self.condition(g);
                }
                self.block(arm.body());
            }
            return;
        }
        let types = self.typed.types.clone();
        let env = exhaust::Env { types: &types };
        let mut rows: HashMap<Type, Vec<Vec<P>>> = HashMap::new();
        let mut arm_alts: Vec<Vec<(Type, TPat)>> = Vec::new();
        let mut any_error = self.damaged;
        for arm in arms {
            let errors_before = self.diags.len();
            self.pat_broken = false;
            let uncovered: Vec<Type> = rtypes
                .iter()
                .filter(|t| {
                    let r = rows.get(*t).cloned().unwrap_or_default();
                    exhaust::missing(&env, &r, &[(*t).clone()]).is_some()
                })
                .cloned()
                .collect();
            let alts = match arm.pattern() {
                None => rtypes
                    .iter()
                    .map(|t| (t.clone(), TPat::wild(t.clone())))
                    .collect(),
                Some(p) => self.except_pattern(p, &rtypes, &uncovered),
            };
            let arm_error = self.diags.len() > errors_before || self.pat_broken;
            any_error |= arm_error;
            let mut kept: Vec<(Type, TPat)> = Vec::new();
            for (t, tp) in &alts {
                let r = rows.get(t).cloned().unwrap_or_default();
                if exhaust::useful(&env, &r, &[tp.skeleton()], std::slice::from_ref(t)) {
                    kept.push((t.clone(), tp.clone()));
                }
            }
            if kept.is_empty() && !arm_error && !self.damaged {
                let end = arm
                    .pattern()
                    .as_ref()
                    .map_or(arm.span().start + "except".len(), |p| p.span().end);
                let span = Span::new(arm.span().file, arm.span().start, end);
                self.err(
                    Diagnostic::error(span, "this `except` can never run")
                        .with_primary_label(
                            "every error it would catch is handled by the clauses above",
                        )
                        .with_note(
                            "remove it, or move it above the clause that handles those errors",
                        ),
                );
            }
            let mut applic: Vec<Type> = Vec::new();
            for (t, _) in &kept {
                if !applic.contains(t) {
                    applic.push(t.clone());
                }
            }
            self.handlers.push(Some(applic));
            let mark = self.narrow.len();
            if let Some(g) = arm.guard() {
                self.condition(g);
                let (when_true, _) = self.facts(g);
                self.narrow.extend(when_true);
            }
            self.block(arm.body());
            self.narrow.truncate(mark);
            self.handlers.pop();
            if arm.guard().is_none() {
                for (t, tp) in &kept {
                    rows.entry(t.clone()).or_default().push(vec![tp.skeleton()]);
                }
            }
            arm_alts.push(kept);
        }
        // What passes up.
        let mut covered: Vec<Type> = Vec::new();
        let mut residual: Vec<Raised> = Vec::new();
        let line = self.line_of(stmt.span());
        for t in &rtypes {
            let ty = t.clone();
            let r = rows.get(t).cloned().unwrap_or_default();
            match exhaust::missing(&env, &r, std::slice::from_ref(&ty)) {
                None => covered.push(t.clone()),
                Some(_) if any_error => covered.push(t.clone()),
                Some(ex) => {
                    let partial = (!r.is_empty()).then(|| {
                        let shown = exhaust::show(&env, &ex[0], &ty);
                        format!(
                            "the `except` clauses at line {line} handle only some `{}` values: `{shown}` isn't handled",
                            self.tname(t)
                        )
                    });
                    for it in raised.iter().filter(|i| i.ty == *t) {
                        let mut it = it.clone();
                        it.partial = partial.clone().or(it.partial);
                        residual.push(it);
                    }
                }
            }
        }
        self.typed.tries.insert(
            stmt.span(),
            TryInfo {
                types: rtypes,
                arms: arm_alts,
                covered,
            },
        );
        self.raise_out(residual);
    }

    pub(crate) fn all_wild(&self, rtypes: &[Type]) -> Vec<(Type, TPat)> {
        rtypes
            .iter()
            .map(|t| (t.clone(), TPat::wild(t.clone())))
            .collect()
    }

    pub(crate) fn named_type_ref(&self, t: DefId) -> Type {
        Type::Named(t, self.decl_name(t).as_str().into(), Vec::new())
    }

    pub(crate) fn one_type_error(&mut self, span: Span, name: &str, ts: &[Type]) {
        let list = self.ticks(ts, "or");
        let first = self.tname(&ts[0]);
        self.err(
            Diagnostic::error(
                span,
                format!("`{name}` would be {list}; a name can hold only one type"),
            )
            .with_note(format!(
                "write one clause per type: `except {first} as {name}:`"
            )),
        );
    }

    /// Resolve an `except` pattern against the error types `rtypes` that can
    /// reach it: the alternatives it can catch, per type.
    pub(crate) fn except_pattern(
        &mut self,
        p: v::Pattern,
        rtypes: &[Type],
        uncovered: &[Type],
    ) -> Vec<(Type, TPat)> {
        match p {
            v::Pattern::PError(_) => {
                self.pat_broken = true;
                self.all_wild(rtypes)
            }
            v::Pattern::PWild(_) => self.all_wild(rtypes),
            v::Pattern::PParen(inner) => self.except_pattern(inner.inner(), rtypes, uncovered),
            v::Pattern::PBind(b) => {
                let ident = b.name();
                let Some(&id) = self.typed.res.bindings.get(&ident.span()) else {
                    return self.all_wild(rtypes);
                };
                match uncovered {
                    [t] => {
                        let ty = t.clone();
                        self.typed.local_types[id.0 as usize] = ty.clone();
                        vec![(
                            t.clone(),
                            TPat {
                                kind: TPatKind::Bind(id),
                                ty,
                            },
                        )]
                    }
                    [] => self.all_wild(rtypes),
                    many => {
                        self.one_type_error(p.span(), ident.text(), many);
                        self.all_wild(rtypes)
                    }
                }
            }
            v::Pattern::PAs(a) => {
                let (pat, name) = (a.pattern(), a.name());
                let inner = self.except_pattern(pat, rtypes, uncovered);
                let Some(&id) = self.typed.res.bindings.get(&name.span()) else {
                    return inner;
                };
                let mut tys: Vec<Type> = Vec::new();
                for (t, _) in &inner {
                    if !tys.contains(t) {
                        tys.push(t.clone());
                    }
                }
                if tys.len() > 1 {
                    let bare = match pat {
                        v::Pattern::PCtor(c) if c.targs().is_none() => Some(c.name()),
                        _ => None,
                    };
                    match bare {
                        Some(head) if tys.iter().all(|t| t.def_id() == tys[0].def_id()) => {
                            self.ambiguous_instances(head.span(), head.text(), &tys);
                        }
                        _ => self.one_type_error(name.span(), name.text(), &tys),
                    }
                    return inner;
                }
                if let Some(t) = tys.first() {
                    self.typed.local_types[id.0 as usize] = t.clone();
                }
                inner
                    .into_iter()
                    .map(|(t, tp)| {
                        let ty = tp.ty.clone();
                        (
                            t,
                            TPat {
                                kind: TPatKind::As(Box::new(tp), id),
                                ty,
                            },
                        )
                    })
                    .collect()
            }
            v::Pattern::POr(o) => {
                let alts: Vec<v::Pattern> = o.alts().collect();
                let mut out = Vec::new();
                let mut firsts = Vec::new();
                for &a in &alts {
                    let r = self.except_pattern(a, rtypes, uncovered);
                    if let Some((_, tp)) = r.first() {
                        firsts.push(tp.clone());
                    }
                    out.extend(r);
                }
                if firsts.len() == alts.len() {
                    self.check_or_bindings(&alts, &firsts);
                }
                out
            }
            v::Pattern::PCtor(c) => {
                let targs = c.targs().map(|t| t.items().collect::<Vec<_>>());
                let args = c.args().map(|a| a.items().collect::<Vec<_>>());
                self.except_ctor(p, c.name(), targs.as_deref(), args.as_deref(), rtypes)
            }
            v::Pattern::PTuple(_) => {
                self.bad_except_pattern(p, true);
                Vec::new()
            }
            v::Pattern::PLit(_) | v::Pattern::PNone(_) | v::Pattern::PList(_) => {
                self.bad_except_pattern(p, false);
                Vec::new()
            }
        }
    }

    /// M4: a bare generic name when several instantiations reach.
    pub(crate) fn ambiguous_instances(&mut self, span: Span, name: &str, tys: &[Type]) {
        let list = self.ticks(tys, "and");
        let first = self.tname(&tys[0]);
        self.err(
            Diagnostic::error(span, format!("`{name}` is raised here as {list}"))
                .with_note(format!("say which one: `except {first} as p:`")),
        );
    }

    pub(crate) fn bad_except_pattern(&mut self, p: v::Pattern, tuple: bool) {
        let mut d = Diagnostic::error(
            p.span(),
            "an `except` pattern must match an error: a type, one of its cases, or `_`",
        );
        if tuple {
            d = d.with_note("to catch several types, write `except A | B:`");
        }
        self.err(d);
    }

    /// The module of the raised type called `name`, which isn't in scope here.
    fn unimported(&self, rtypes: &[Type], name: &str) -> Option<String> {
        let id = rtypes.iter().find_map(|t| match t {
            Type::Named(id, n, _) if &**n == name => Some(*id),
            _ => None,
        })?;
        let module = self.typed.res.type_module(id);
        Some(self.typed.res.modules[module].name.clone())
    }

    pub(crate) fn except_ctor(
        &mut self,
        p: v::Pattern,
        name: v::Name,
        targs: Option<&[v::TypeExpr]>,
        args: Option<&[v::Parg]>,
        rtypes: &[Type],
    ) -> Vec<(Type, TPat)> {
        let n = name.text();
        if targs.is_none() && args.is_none() {
            let param = self
                .tparams
                .iter()
                .rev()
                .find(|(pn, _)| pn == n)
                .map(|(_, t)| t.clone());
            if let Some(pt) = param {
                if rtypes.contains(&pt) {
                    return vec![(pt.clone(), TPat::wild(pt))];
                }
                let list = self.ticks(rtypes, "and");
                self.err(
                    Diagnostic::error(name.span(), format!("`{n}` is never raised in this `try`"))
                        .with_note(format!("this `try` can raise {list}")),
                );
                return Vec::new();
            }
        }
        let tid = self.typed.res.type_named(p.span().file, n);
        let mut shown = n.to_string();
        if let Some(t) = tid {
            let cands: Vec<Type> = rtypes
                .iter()
                .filter(|r| r.def_id() == Some(t))
                .cloned()
                .collect();
            let mut chosen = cands.clone();
            if let Some(ts) = targs {
                let lowered: Vec<Type> = ts.iter().map(|&te| self.lower(te, false)).collect();
                self.typed.type_refs.insert(name.span(), t);
                if lowered.iter().any(Type::is_error) {
                    return Vec::new();
                }
                let want = Type::Named(t, n.into(), lowered);
                shown = want.to_string();
                chosen = cands.iter().filter(|c| **c == want).cloned().collect();
            } else if cands.len() > 1 && args.is_some() {
                self.typed.type_refs.insert(name.span(), t);
                self.ambiguous_instances(name.span(), n, &cands);
                return Vec::new();
            }
            if !chosen.is_empty() {
                self.typed.type_refs.insert(name.span(), t);
                return chosen
                    .into_iter()
                    .map(|ty| {
                        if args.is_none() && self.typed.enum_info(t).is_some() {
                            return (ty.clone(), TPat::wild(ty));
                        }
                        let tp = self.ctor_pattern(p, name, args, &ty);
                        (ty, tp)
                    })
                    .collect();
            }
        }
        let holders: Vec<Type> = rtypes
            .iter()
            .filter(|t| {
                t.def_id().is_some_and(|t| {
                    self.typed
                        .enum_info(t)
                        .is_some_and(|e| e.variants.iter().any(|v| v.name == *n))
                })
            })
            .cloned()
            .collect();
        match holders.as_slice() {
            [h] => {
                let tp = self.ctor_pattern(p, name, args, h);
                vec![(h.clone(), tp)]
            }
            [] => {
                let list = self.ticks(rtypes, "and");
                let is_error_type = tid.is_some_and(|t| {
                    self.error_type_of(&self.named_type_ref(t)).is_ok()
                        || !self.typed.types[t.0 as usize].params.is_empty()
                });
                if let (Some(t), true) = (tid, is_error_type) {
                    self.typed.type_refs.insert(name.span(), t);
                    let mut d = Diagnostic::error(
                        name.span(),
                        format!("`{shown}` is never raised in this `try`"),
                    )
                    .with_note(format!("this `try` can raise {list}"));
                    if let Some(e) = rtypes.iter().find(|r| matches!(r, Type::Param(..))) {
                        d = d.with_note(format!(
                            "`{e}` may be `{shown}` when this is called, but here it is only known as `{e}`; catch it with `except {e}:`"
                        ));
                    }
                    self.err(d);
                } else if tid.is_some() {
                    self.bad_except_pattern(p, false);
                } else if let Some(module) = self.unimported(rtypes, n) {
                    self.err(
                        Diagnostic::error(name.span(), format!("`{n}` isn't imported"))
                            .with_note(format!("add `from {module} import {n}` at the top")),
                    );
                } else {
                    self.err(
                        Diagnostic::error(
                            name.span(),
                            format!("no error raised in this `try` has a case `{n}`"),
                        )
                        .with_note(format!("this `try` can raise {list}")),
                    );
                }
                Vec::new()
            }
            many => {
                let a = self.tname(&many[0]);
                let b = self.tname(&many[1]);
                self.err(
                    Diagnostic::error(
                        name.span(),
                        format!("`{n}` is a case of both `{a}` and `{b}`"),
                    )
                    .with_note(format!(
                        "catch the type and `match` inside: `except {a} as e:`"
                    )),
                );
                Vec::new()
            }
        }
    }

    /// `x = e except err: block` on a call that can raise, `x = e except:
    /// block` on an optional.
    pub(crate) fn except_let(
        &mut self,
        target: v::Target,
        ty: Option<v::TypeExpr>,
        value: v::Expr,
        ex: v::Except,
    ) {
        self.frames.push(Vec::new());
        // The annotation is the expected type of the call (`Page.decode`
        // needs it to pick its type arguments).
        let declared = ty.map(|te| self.lower(te, false));
        let vt = match &declared {
            Some(d) => self.synth_with(value, d.clone()),
            None => self.synth(value),
        };
        let raised = self.frames.pop().unwrap_or_default();
        let mut raised_types: Vec<Type> = Vec::new();
        for r in &raised {
            if !raised_types.contains(&r.ty) {
                raised_types.push(r.ty.clone());
            }
        }
        let (ok, err) = match &vt {
            _ if !raised_types.is_empty() => {
                // Every error of the whole right-hand side is handled here.
                let mut err = Type::Error;
                if let Some(b) = ex.binding().filter(|b| b.text() != "_") {
                    if raised_types.len() == 1 {
                        err = raised_types[0].clone();
                    } else {
                        let names: Vec<String> =
                            raised_types.iter().map(|t| format!("`{t}`")).collect();
                        let list = match names.split_last() {
                            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
                            None => String::new(),
                        };
                        self.err(
                            Diagnostic::error(
                                b.span(),
                                format!(
                                    "`{}` would be {list}; a name can hold only one type",
                                    b.text()
                                ),
                            )
                            .with_note("use a `try` with one `except` clause per type"),
                        );
                    }
                }
                self.typed.excepts.insert(
                    value.span(),
                    ExceptKind::Raised {
                        types: raised_types.clone(),
                    },
                );
                (vt.clone(), err)
            }
            Type::Error => (Type::Error, Type::Error),
            Type::Optional(inner) => {
                if let Some(b) = ex.binding() {
                    self.err(
                        Diagnostic::error(
                            b.span(),
                            "`except` on a `T | None` has no error to name",
                        )
                        .with_note("write `except:` with no name"),
                    );
                }
                self.typed
                    .excepts
                    .insert(value.span(), ExceptKind::Optional);
                ((**inner).clone(), Type::Error)
            }
            other => {
                self.err(
                    Diagnostic::error(
                        value.span(),
                        format!("`except` needs a call that can raise or a `T | None`, but this is `{other}`"),
                    )
                    .with_primary_label(format!("this is `{other}`, which can't fail"))
                    .with_note("`except` handles the errors of a call that can raise, or the `None` of a `T | None`"),
                );
                (Type::Error, Type::Error)
            }
        };
        if let Some(b) = ex.binding() {
            if let Some(&id) = self.typed.res.bindings.get(&b.span()) {
                self.typed.local_types[id.0 as usize] = err;
            }
        }
        let mark = self.narrow.len();
        self.handlers
            .push((!raised_types.is_empty()).then(|| raised_types.clone()));
        self.block(ex.block());
        self.handlers.pop();
        self.narrow.truncate(mark);
        if !self.damaged && flow::block_flow(ex.block(), &self.unknown_stmts) == flow::Flow::Falls {
            self.err(
                Diagnostic::error(ex.span(), "the `except` block must leave the function")
                    .with_primary_label("this block can reach its end")
                    .with_note("end it with a `return` or a `raise`; after an `except`, the name holds the success value, so the failure case must not continue"),
            );
        }
        let t = match (ty, declared) {
            (Some(te), Some(declared)) => {
                if !ok.is_error() && !is_subtype(&ok, &declared) {
                    self.err(
                        Diagnostic::error(
                            value.span(),
                            format!("expected `{declared}`, found `{ok}`"),
                        )
                        .with_primary_label(format!("the success value is `{ok}`"))
                        .with_label(te.span(), "expected because of this annotation"),
                    );
                }
                declared
            }
            _ => ok,
        };
        self.bind_types(target, t);
    }
}
