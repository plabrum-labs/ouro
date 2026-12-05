//! Function values: lambdas, functions and methods used as values, and calls
//! through a function value. See `docs/decisions.md` ("Functions as values").

use super::*;

impl Checker<'_> {
    /// `fn(x, y: T) -> R => body`. Parameter types and the result come from
    /// the expected function type when there is one; the errors the body can
    /// raise are inferred, or checked against the expected set.
    pub(super) fn lambda(&mut self, e: &Expr, l: &Lambda) -> Type {
        let hint = self.cur_hint.take();
        let hole = matches!(hint, Some(Type::Error));
        let mut exp: Option<(Vec<Type>, Type, Vec<Type>)> = None;
        let mut expected_text = String::new();
        match hint.as_ref().map(Type::without_none) {
            Some(
                t @ Type::Fn {
                    params,
                    ret,
                    raises,
                },
            ) => {
                expected_text = t.to_string().replace("<unknown>", "_");
                exp = Some((params.clone(), (**ret).clone(), raises.clone()));
            }
            Some(Type::Error) | None => {}
            Some(other) => {
                let d = Diagnostic::error(e.span, format!("expected `{other}`, found a function"))
                    .with_primary_label("this is a lambda");
                self.err(d);
                self.lambda_body_only(l);
                return Type::Error;
            }
        }
        let exp_has_hole = exp
            .as_ref()
            .is_some_and(|(ps, r, _)| r.is_error() || ps.iter().any(Type::is_error));
        let mut arity_bad = false;
        let mut quiet_infer = hole;
        if let Some((ps, ..)) = &exp {
            if ps.len() != l.params.len() {
                let span = match l.params.last() {
                    Some(p) => l.fn_span.to(p.span),
                    None => l.fn_span,
                };
                let n = l.params.len();
                let m = ps.len();
                let s = if n == 1 { "" } else { "s" };
                let msg = if exp_has_hole {
                    format!("this lambda takes {n} parameter{s}, but it is called with {m}")
                } else {
                    format!("this lambda takes {n} parameter{s}, but `{expected_text}` takes {m}")
                };
                self.err(Diagnostic::error(span, msg));
                exp = None;
                arity_bad = true;
                quiet_infer = true;
            }
        }
        // Parameter types.
        let mut params: Vec<Type> = Vec::new();
        let mut reported = false;
        for (i, p) in l.params.iter().enumerate() {
            let ep = exp
                .as_ref()
                .and_then(|(ps, ..)| ps.get(i))
                .filter(|t| !t.is_error())
                .cloned();
            let t = match (&p.ty, ep) {
                (Some(ann), ep) => {
                    let a = self.lower(ann, false);
                    match ep {
                        Some(ep) if !a.is_error() && !same(&ep, &a) => {
                            self.err(
                                Diagnostic::error(
                                    ann.span,
                                    format!(
                                        "`{}` is declared `{a}`, but this function is called with `{ep}`",
                                        p.name.name
                                    ),
                                )
                                .with_note(format!("the expected type is `{expected_text}`")),
                            );
                            ep
                        }
                        Some(ep) if a.is_error() => ep,
                        _ => a,
                    }
                }
                (None, Some(ep)) => ep,
                (None, None) => {
                    if !quiet_infer && !reported {
                        reported = true;
                        self.err(
                            Diagnostic::error(
                                p.name.span,
                                format!("can't tell the type of the lambda parameter `{}`", p.name.name),
                            )
                            .with_primary_label(format!("nothing here says what `{}` is", p.name.name))
                            .with_note("write its type, as in `fn(x: int) => ...`, or pass the lambda where a function type is expected, such as to `map`"),
                        );
                    }
                    Type::Error
                }
            };
            if let Some(&id) = self.typed.res.bindings.get(&p.name.span) {
                self.typed.local_types[id.0 as usize] = t.clone();
            }
            params.push(t);
        }
        // The result.
        let declared = l.ret.as_ref().map(|r| self.lower(r, false));
        let exp_ret = exp
            .as_ref()
            .map(|(_, r, _)| r.clone())
            .filter(|r| !r.is_error());
        if let (Some(d), Some(er), Some(ann)) = (&declared, &exp_ret, &l.ret) {
            if !d.is_error() && !same(d, er) {
                self.err(Diagnostic::error(
                    ann.span,
                    format!("this lambda returns `{d}`, but `{expected_text}` returns `{er}`"),
                ));
            }
        }
        let target = match (&declared, exp_ret) {
            (Some(d), _) if !d.is_error() => Some(d.clone()),
            (_, Some(er)) => Some(er),
            _ => None,
        };
        // The body, in a frame of its own: its errors belong to the lambda.
        self.frames.push(Vec::new());
        let ret = match &target {
            Some(t) => {
                let ret_span = l.ret.as_ref().map(|r| r.span);
                self.check(&l.body, t, &Ctx::LambdaBody { ret_span });
                t.clone()
            }
            None => {
                let t = self.synth(&l.body);
                match &declared {
                    Some(d) if t.is_error() => d.clone(),
                    _ => t,
                }
            }
        };
        let raised = self.frames.pop().unwrap_or_default();
        let raises = match &exp {
            Some((_, _, allowed)) if !allowed.contains(&Type::Error) => {
                self.lambda_raises(l, &expected_text, allowed, &raised);
                allowed.clone()
            }
            _ => {
                let mut v: Vec<Type> = Vec::new();
                for r in &raised {
                    if !v.contains(&r.ty) {
                        v.push(r.ty.clone());
                    }
                }
                v
            }
        };
        if arity_bad {
            // Already reported; the type would only add a mismatch.
            return Type::Error;
        }
        Type::func(params, ret, raises)
    }

    /// Resolve a lambda's body for the editor after an error that leaves its
    /// type unknown: parameters get their annotations or `Error`.
    fn lambda_body_only(&mut self, l: &Lambda) {
        for p in &l.params {
            let t = match &p.ty {
                Some(ann) => self.lower(ann, false),
                None => Type::Error,
            };
            if let Some(&id) = self.typed.res.bindings.get(&p.name.span) {
                self.typed.local_types[id.0 as usize] = t;
            }
        }
        self.frames.push(Vec::new());
        self.synth_with(&l.body, Type::Error);
        self.frames.pop();
    }

    /// The errors a lambda's body raises must be in the expected set.
    fn lambda_raises(
        &mut self,
        l: &Lambda,
        expected: &str,
        allowed: &[Type],
        raised: &[errors::Raised],
    ) {
        let mut sites: Vec<Span> = Vec::new();
        for r in raised {
            if !sites.contains(&r.site) {
                sites.push(r.site);
            }
        }
        for site in sites {
            let group: Vec<&errors::Raised> = raised.iter().filter(|r| r.site == site).collect();
            let mut bad: Vec<Type> = Vec::new();
            for r in &group {
                if !allowed.contains(&r.ty) && !bad.contains(&r.ty) {
                    bad.push(r.ty.clone());
                }
            }
            if bad.is_empty() {
                continue;
            }
            let list = self.ticks(&bad, "and");
            let mut all: Vec<Type> = allowed.to_vec();
            all.extend(bad.iter().cloned());
            let callee = group[0].callee.clone().unwrap_or_else(|| "this".into());
            let d = Diagnostic::error(
                site,
                format!("`{callee}` can raise {list}, which `{expected}` doesn't allow"),
            )
            .with_primary_label(format!("this call can raise {list}"))
            .with_label(l.fn_span, "in this lambda")
            .with_note(format!(
                "handle it inside a `def` with `try`/`except` and pass that function instead, or allow it in the function type: `... raises {}`",
                self.bar(&all)
            ));
            self.err(d);
        }
    }

    /// A top-level `def` used as a value.
    pub(super) fn func_value(&mut self, span: Span, f: FuncId, name: &str) -> Type {
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            return Type::Error;
        };
        if !sig.tparams.is_empty() {
            self.err(
                Diagnostic::error(
                    span,
                    format!("`{name}` is generic, so it can't be used as a value yet"),
                )
                .with_note(format!(
                    "wrap it in a lambda, which fixes its types: `fn(x) => {name}(x)`"
                )),
            );
            return Type::Error;
        }
        let params: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
        Type::func(params, sig.ret.clone(), sig.raises.clone())
    }

    /// `Record.method` as a function value: the method with the record as
    /// its first parameter. Returns `None` when `base` isn't a record type
    /// naming a method (the caller goes on as for an ordinary field).
    pub(super) fn method_value(&mut self, e: &Expr, base: &Expr, name: &Ident) -> Option<Type> {
        let sb = strip_parens(base);
        if !matches!(sb.kind, ExprKind::Name(_)) {
            return None;
        }
        let Some(Res::Type(id)) = self.typed.res.uses.get(&sb.span).copied() else {
            return None;
        };
        self.typed.any_record(id)?;
        let f = self.typed.member_func(id, &name.name)?;
        let decl = self.typed.res.func_decl(self.module, f);
        if decl.head == DeclHead::Property {
            return None;
        }
        self.typed.expr_types.insert(base.span, Type::Error);
        self.typed.member_refs.insert(name.span, MemberRef::Func(f));
        if decl.private.is_some() && !self.in_file_of(id, name.span) {
            self.private_member(id, name, "method");
        }
        let tname = self.typed.types[id.0 as usize].name.clone();
        if !self.typed.types[id.0 as usize].params.is_empty() {
            self.err(
                Diagnostic::error(
                    e.span,
                    format!("methods of the generic record `{tname}` can't be used as values yet"),
                )
                .with_note(format!(
                    "wrap it in a lambda: `fn(x) => x.{}(...)`",
                    name.name
                )),
            );
            return Some(Type::Error);
        }
        let sig = self.typed.sigs[f.0 as usize].clone()?;
        self.typed.accesses.insert(e.span, Access::Method(f));
        let params: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
        Some(Type::func(params, sig.ret.clone(), sig.raises.clone()))
    }

    /// A call through a function value of type `ft` (a `Type::Fn`).
    pub(super) fn call_value(&mut self, call: &Expr, func: &Expr, ft: Type, args: &[Arg]) -> Type {
        let Type::Fn {
            params,
            ret,
            raises,
        } = &ft
        else {
            unreachable!("call_value takes a function type")
        };
        let callee = self.short(func, "this function");
        if let Some(a) = args.iter().find(|a| a.name.is_some()) {
            let kw = a.name.as_ref().unwrap();
            self.err(
                Diagnostic::error(kw.span, "a function value takes its arguments by position")
                    .with_note(format!(
                        "`{callee}` is a `{ft}`; a function type has no parameter names"
                    )),
            );
            self.synth_args(args);
            return (**ret).clone();
        }
        let n = params.len();
        let m = args.len();
        if n != m {
            let at = args.get(n).map_or(call.span, |a| a.span);
            self.err(
                Diagnostic::error(
                    at,
                    format!(
                        "`{callee}` takes {n} argument{}, but {m} {} given",
                        if n == 1 { "" } else { "s" },
                        if m == 1 { "was" } else { "were" }
                    ),
                )
                .with_note(format!("`{callee}` is a `{ft}`")),
            );
            for (i, a) in args.iter().enumerate() {
                match params.get(i) {
                    Some(p) => self.check(
                        &a.value,
                        p,
                        &Ctx::ValueArg {
                            callee: &callee,
                            index: i + 1,
                        },
                    ),
                    None => {
                        self.synth_with(&a.value, Type::Error);
                    }
                }
            }
            return (**ret).clone();
        }
        for (i, (a, p)) in args.iter().zip(params).enumerate() {
            self.check(
                &a.value,
                p,
                &Ctx::ValueArg {
                    callee: &callee,
                    index: i + 1,
                },
            );
        }
        self.typed.calls.insert(call.span, CallKind::FnValue);
        self.call_raises(call, func, raises.clone(), true);
        (**ret).clone()
    }

    /// A call whose callee has type `t`: a function value is called, an
    /// optional one needs a check first, anything else isn't a function.
    pub(super) fn call_typed(
        &mut self,
        call: &Expr,
        func: &Expr,
        t: Type,
        args: &[Arg],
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
                self.err(Diagnostic::error(func.span, msg));
                self.synth_args(args);
                Type::Error
            }
        }
    }
}
