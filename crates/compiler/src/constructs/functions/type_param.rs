//! `type[T]` parameters: a type passed as an argument fixes `T`. Nothing of
//! one exists at runtime.

use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::infer::Infer;
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::types::Type;

impl Checker<'_> {
    /// A parameter's type: `type[T]` is allowed here and nowhere else.
    pub(crate) fn lower_param(&mut self, t: v::TypeExpr, quiet: bool) -> Type {
        if let v::TypeExpr::TName(tn) = t {
            let args: Vec<v::TypeExpr> = tn.args().collect();
            if tn.name().text() == "type" && args.len() == 1 {
                return match self.lower(args[0], quiet) {
                    p @ Type::Param(..) => Type::TypeOf(Box::new(p)),
                    Type::Error => Type::Error,
                    _ => {
                        if !quiet {
                            self.err(
                                Diagnostic::error(
                                    t.span(),
                                    "`type[...]` takes a type parameter of the function",
                                )
                                .with_note("write `def f[T](x: type[T])`"),
                            );
                        }
                        Type::Error
                    }
                };
            }
        }
        self.lower(t, quiet)
    }

    /// `type[...]` anywhere but a parameter.
    pub(crate) fn type_of_elsewhere(&mut self, t: v::TypeExpr, quiet: bool) -> Type {
        if !quiet {
            self.err(
                Diagnostic::error(t.span(), "`type[...]` is only allowed as a parameter type")
                    .with_note(
                        "a function takes a type as `def f[T](x: type[T])`; elsewhere write the type itself",
                    ),
            );
        }
        Type::Error
    }

    /// The type an argument names (`Note`, `Box[int]`, `T`, or a `type[T]`
    /// parameter passed on).
    fn expr_as_type(&mut self, e: v::Expr) -> Option<Type> {
        match strip_parens(e) {
            v::Expr::Name(n) => {
                let sp = strip_parens(e).span();
                match self.typed.res.uses.get(&sp).copied() {
                    Some(Res::Type(id)) if self.typed.types[id.0 as usize].params.is_empty() => {
                        Some(self.named_type(id))
                    }
                    Some(Res::Local(id)) => match &self.typed.local_types[id.0 as usize] {
                        Type::TypeOf(t) => Some((**t).clone()),
                        _ => None,
                    },
                    None => self
                        .tparams
                        .iter()
                        .rev()
                        .find(|(name, _)| *name == n.text())
                        .map(|(_, t)| t.clone()),
                    _ => None,
                }
            }
            v::Expr::Index(x) => {
                let v::Expr::Name(_) = strip_parens(x.base()) else {
                    return None;
                };
                let Some(Res::Type(id)) = self
                    .typed
                    .res
                    .uses
                    .get(&strip_parens(x.base()).span())
                    .copied()
                else {
                    return None;
                };
                let items: Vec<v::Expr> = match strip_parens(x.index()) {
                    v::Expr::Tuple(t) => t.items().collect(),
                    one => vec![one],
                };
                let targs: Vec<Type> = items
                    .into_iter()
                    .map(|i| self.expr_as_type(i))
                    .collect::<Option<_>>()?;
                if targs.len() != self.typed.types[id.0 as usize].params.len() {
                    return None;
                }
                match self.named_type(id) {
                    Type::Named(i, n, _) => Some(Type::Named(i, n, targs)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Record the spans of a type written as an argument so no later stage
    /// looks for a value there.
    fn mark_type_arg(&mut self, e: v::Expr) {
        self.typed.expr_types.insert(e.span(), Type::Error);
        if let v::Expr::Index(x) = strip_parens(e) {
            self.typed.expr_types.insert(x.base().span(), Type::Error);
        }
    }

    /// Check an argument for a `type[inner]` parameter.
    pub(crate) fn type_arg<'e>(
        &mut self,
        value: v::Expr<'e>,
        inner: &Type,
        fname: &str,
        param: &str,
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        let Some(found) = self.expr_as_type(value) else {
            if !matches!(
                self.typed.res.uses.get(&strip_parens(value).span()),
                Some(Res::Type(_))
            ) {
                self.synth(value);
            }
            self.err(
                Diagnostic::error(
                    value.span(),
                    format!(
                        "`{fname}` takes a type for `{param}`, not a value: write the type's name"
                    ),
                )
                .with_note("pass the name of a record or enum, not a value of it"),
            );
            if let Some(inf) = infer {
                inf.saw_error = true;
            }
            return;
        };
        self.mark_type_arg(value);
        match infer {
            Some(inf) if inner.has_params() => {
                self.unify_arg(inf, inner, &found, value);
            }
            _ => {
                if !crate::pipeline::sema::types::is_subtype(&found, inner)
                    || !crate::pipeline::sema::types::is_subtype(inner, &found)
                {
                    self.err(Diagnostic::error(
                        value.span(),
                        format!("expected the type `{inner}`, found `{found}`"),
                    ));
                }
            }
        }
    }
}
