//! Lambdas: `fn(x, y: T) -> R => body`, typed from the expected function type.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::tree::v;

use crate::constructs::errors::raises as errors;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::types::*;

impl Checker<'_> {
    /// `fn(x, y: T) -> R => body`. Parameter types and the result come from
    /// the expected function type when there is one; the errors the body can
    /// raise are inferred, or checked against the expected set.
    pub(crate) fn lambda(&mut self, e: v::Expr, l: v::Lambda) -> Type {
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
                    ..
                },
            ) => {
                expected_text = t.to_string().replace("<unknown>", "_");
                exp = Some((params.clone(), (**ret).clone(), raises.clone()));
            }
            Some(Type::Error) | None => {}
            Some(other) => {
                let d =
                    Diagnostic::error(e.span(), format!("expected `{other}`, found a function"))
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
            if ps.len() != l.params().items().len() {
                let fn_span = kw_span(l.kw(), e.span());
                let span = match l.params().items().last() {
                    Some(p) => fn_span.to(p.span()),
                    None => fn_span,
                };
                let n = l.params().items().len();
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
        for (i, p) in l.params().items().enumerate() {
            let ep = exp
                .as_ref()
                .and_then(|(ps, ..)| ps.get(i))
                .filter(|t| !t.is_error())
                .cloned();
            let t = match (p.ty(), ep) {
                (Some(ann), ep) => {
                    let a = self.lower(ann, false);
                    match ep {
                        Some(ep) if !a.is_error() && !same(&ep, &a) => {
                            self.err(
                                Diagnostic::error(
                                    ann.span(),
                                    format!(
                                        "`{}` is declared `{a}`, but this function is called with `{ep}`",
                                        p.name()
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
                                p.name_span(),
                                format!("can't tell the type of the lambda parameter `{}`", p.name()),
                            )
                            .with_primary_label(format!("nothing here says what `{}` is", p.name()))
                            .with_note("write its type, as in `fn(x: int) => ...`, or pass the lambda where a function type is expected, such as to `map`"),
                        );
                    }
                    Type::Error
                }
            };
            if let Some(&id) = self.typed.res.bindings.get(&p.name_span()) {
                self.typed.local_types[id.0 as usize] = t.clone();
            }
            params.push(t);
        }
        // The result.
        let declared = l.ret().map(|r| self.lower(r, false));
        let exp_ret = exp
            .as_ref()
            .map(|(_, r, _)| r.clone())
            .filter(|r| !r.is_error());
        if let (Some(d), Some(er), Some(ann)) = (&declared, &exp_ret, l.ret()) {
            if !d.is_error() && !same(d, er) {
                self.err(Diagnostic::error(
                    ann.span(),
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
                let ret_span = l.ret().as_ref().map(|r| r.span());
                self.check(l.body(), t, &Ctx::LambdaBody { ret_span });
                t.clone()
            }
            None => {
                let t = self.synth(l.body());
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
    fn lambda_body_only(&mut self, l: v::Lambda) {
        for p in l.params().items() {
            let t = match p.ty() {
                Some(ann) => self.lower(ann, false),
                None => Type::Error,
            };
            if let Some(&id) = self.typed.res.bindings.get(&p.name_span()) {
                self.typed.local_types[id.0 as usize] = t;
            }
        }
        self.frames.push(Vec::new());
        self.synth_with(l.body(), Type::Error);
        self.frames.pop();
    }

    /// The errors a lambda's body raises must be in the expected set.
    fn lambda_raises(
        &mut self,
        l: v::Lambda,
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
            .with_label(kw_span(l.kw(), l.span()), "in this lambda")
            .with_note(format!(
                "handle it inside a `def` with `try`/`except` and pass that function instead, or allow it in the function type: `... raises {}`",
                self.bar(&all)
            ));
            self.err(d);
        }
    }
}
