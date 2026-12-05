//! The methods of `list[T]`: `map`, `filter`, `fold`, `sorted`, `any`, `all`
//! and `find`. See `docs/decisions.md` ("Functions as values").

use super::*;

impl Checker<'_> {
    /// Whether values of `t` have a sort-key order: `int`, `float`, `str`,
    /// `Date`, a record that wraps an `int`, `float` or `str`, and tuples of
    /// those.
    pub(super) fn is_ord(&self, t: &Type) -> bool {
        match t {
            Type::Int | Type::Float | Type::Str | Type::Date | Type::Error => true,
            Type::Tuple(ts) => ts.iter().all(|t| self.is_ord(t)),
            Type::Named(..) => matches!(
                self.typed.erase(t),
                Type::Int | Type::Float | Type::Str | Type::Error
            ),
            _ => false,
        }
    }

    /// The note that says what an order-less type can do instead.
    fn ord_note(&self, t: &Type) -> String {
        match t {
            Type::Named(id, ..)
                if self.typed.record(*id).is_some() || self.typed.enum_info(*id).is_some() =>
            {
                "to sort by a record, return a tuple of its fields: `key=fn(x) => (x.a, x.b)`".into()
            }
            Type::Param(..) => "a type parameter isn't ordered; pass a `key` that returns an `int`, `float`, `str` or `Date`".into(),
            Type::Optional(_) => "an optional isn't ordered; handle `None` in the key, as in `key=fn(x) => x.n if x.n is not None else 0`".into(),
            _ => "keys can be `int`, `float`, `str`, `Date`, or tuples of those (compared item by item)".into(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn list_method(
        &mut self,
        call: &Expr,
        callee: &Expr,
        base: &Expr,
        elem: &Type,
        name: &Ident,
        args: &[Arg],
        hint: Option<Type>,
    ) -> Type {
        let n = name.name.as_str();
        let method = match n {
            "map" => ListMethod::Map,
            "filter" => ListMethod::Filter,
            "fold" => ListMethod::Fold,
            "sorted" => ListMethod::Sorted,
            "any" => ListMethod::Any,
            "all" => ListMethod::All,
            "find" => ListMethod::Find,
            _ => {
                let bt = Type::List(Box::new(elem.clone()));
                let note = match n {
                    "append" | "extend" | "insert" | "pop" | "remove" => {
                        "lists are immutable; build a new list with `xs + [x]`"
                    }
                    "sort" => "lists are immutable; `xs.sorted()` returns a sorted copy",
                    "reduce" => "did you mean `fold`? `xs.fold(init, fn(acc, x) => ...)`",
                    "reverse" | "reversed" => "there is no `reversed`; sort with a negated key, as in `xs.sorted(key=fn(x) => -x)`",
                    _ => "lists have `map`, `filter`, `fold`, `sorted`, `any`, `all` and `find`",
                };
                self.err(
                    Diagnostic::error(name.span, format!("{} has no method `{n}`", article(&bt)))
                        .with_note(note),
                );
                self.synth_args(args);
                return Type::Error;
            }
        };
        // Argument shape.
        let bad_shape = |c: &mut Self, at: Span, msg: String, note: Option<String>| {
            let mut d = Diagnostic::error(at, msg);
            if let Some(note) = note {
                d = d.with_note(note);
            }
            c.err(d);
            c.synth_args(args);
        };
        let plural = |k: usize| {
            if k == 1 {
                "was".to_string()
            } else {
                "were".to_string()
            }
        };
        match method {
            ListMethod::Map
            | ListMethod::Filter
            | ListMethod::Any
            | ListMethod::All
            | ListMethod::Find => {
                if let Some(a) = args.iter().find(|a| a.name.is_some()) {
                    bad_shape(
                        self,
                        a.name.as_ref().unwrap().span,
                        format!("`{n}` doesn't take keyword arguments"),
                        None,
                    );
                    return Type::Error;
                }
                if args.len() != 1 {
                    let at = args.get(1).map_or(call.span, |a| a.span);
                    bad_shape(
                        self,
                        at,
                        format!(
                            "`{n}` takes 1 argument (a function), but {} {} given",
                            args.len(),
                            plural(args.len())
                        ),
                        None,
                    );
                    return Type::Error;
                }
            }
            ListMethod::Fold => {
                if let Some(a) = args.iter().find(|a| a.name.is_some()) {
                    bad_shape(
                        self,
                        a.name.as_ref().unwrap().span,
                        "`fold` doesn't take keyword arguments".into(),
                        None,
                    );
                    return Type::Error;
                }
                if args.len() != 2 {
                    let at = args.get(2).map_or(call.span, |a| a.span);
                    bad_shape(
                        self,
                        at,
                        format!(
                            "`fold` takes 2 arguments (a starting value and a function), but {} {} given",
                            args.len(),
                            plural(args.len())
                        ),
                        None,
                    );
                    return Type::Error;
                }
            }
            ListMethod::Sorted | ListMethod::SortedBy => {
                if let Some(a) = args.iter().find(|a| a.name.is_none()) {
                    bad_shape(
                        self,
                        a.span,
                        "`sorted` takes its key by name: `xs.sorted(key=...)`".into(),
                        None,
                    );
                    return Type::Error;
                }
                if let Some(a) = args
                    .iter()
                    .find(|a| a.name.as_ref().is_some_and(|k| k.name != "key"))
                {
                    let kw = a.name.as_ref().unwrap();
                    let note = (kw.name == "reverse").then(|| {
                        "there is no `reverse=`; to sort from largest to smallest, negate a number key: `key=fn(x) => -x.n`".to_string()
                    });
                    bad_shape(
                        self,
                        kw.span,
                        format!("`sorted` has no parameter named `{}`", kw.name),
                        note,
                    );
                    return Type::Error;
                }
                if args.len() > 1 {
                    bad_shape(self, args[1].span, "`key` is given twice".into(), None);
                    return Type::Error;
                }
            }
        }
        let _ = base;
        let list_elem = hint
            .as_ref()
            .and_then(|h| match h.without_none() {
                Type::List(u) => Some((**u).clone()),
                _ => None,
            })
            // A hint with a hole in it (from a generic argument still being
            // inferred) would give the lambda a partly unknown result type.
            .filter(|u| !u.has_error());
        match method {
            ListMethod::Sorted | ListMethod::SortedBy => {
                if args.is_empty() {
                    if !self.is_ord(elem) {
                        let note = self.ord_note(elem);
                        self.err(
                            Diagnostic::error(
                                call.span,
                                format!("`sorted()` can't order `{elem}` values; pass `key=`"),
                            )
                            .with_note(note),
                        );
                        return Type::Error;
                    }
                    self.typed
                        .calls
                        .insert(call.span, CallKind::ListMethod(ListMethod::Sorted));
                    return Type::List(Box::new(elem.clone()));
                }
                let Some((k, raises)) =
                    self.callback(n, &args[0].value, vec![elem.clone()], None, None)
                else {
                    return Type::Error;
                };
                if !self.is_ord(&k) {
                    let note = self.ord_note(&k);
                    self.err(
                        Diagnostic::error(
                            args[0].value.span,
                            format!("`sorted` can't order keys of type `{k}`"),
                        )
                        .with_note(note),
                    );
                    return Type::Error;
                }
                self.typed
                    .calls
                    .insert(call.span, CallKind::ListMethod(ListMethod::SortedBy));
                self.call_raises(call, callee, raises, true);
                Type::List(Box::new(elem.clone()))
            }
            ListMethod::Map => {
                let Some((u, raises)) =
                    self.callback(n, &args[0].value, vec![elem.clone()], None, list_elem)
                else {
                    return Type::Error;
                };
                self.typed
                    .calls
                    .insert(call.span, CallKind::ListMethod(method));
                self.call_raises(call, callee, raises, true);
                Type::List(Box::new(u))
            }
            ListMethod::Filter | ListMethod::Any | ListMethod::All | ListMethod::Find => {
                let Some((_, raises)) = self.callback(
                    n,
                    &args[0].value,
                    vec![elem.clone()],
                    Some(Type::Bool),
                    None,
                ) else {
                    return Type::Error;
                };
                self.typed
                    .calls
                    .insert(call.span, CallKind::ListMethod(method));
                self.call_raises(call, callee, raises, true);
                match method {
                    ListMethod::Filter => Type::List(Box::new(elem.clone())),
                    ListMethod::Find => optional(elem.clone()),
                    _ => Type::Bool,
                }
            }
            ListMethod::Fold => {
                let init = &args[0].value;
                // The accumulator's type comes from `init`. The expected
                // type is used only when `init` can't say on its own (`[]`
                // or `None`); otherwise a wider expected type such as
                // `int | None` would make `acc` optional. A hint with a hole
                // in it is never used.
                let acc = match hint.as_ref().filter(|h| !h.has_error()) {
                    Some(h) if needs_context(init) => {
                        let param = ParamSig {
                            name: "init".into(),
                            span: None,
                            ty: h.clone(),
                        };
                        self.check(
                            init,
                            h,
                            &Ctx::Arg {
                                func: "fold",
                                param: &param,
                            },
                        );
                        h.clone()
                    }
                    Some(h) => self.synth_hinted(init, h),
                    None => self.synth(init),
                };
                let Some((_, raises)) = self.callback(
                    n,
                    &args[1].value,
                    vec![acc.clone(), elem.clone()],
                    Some(acc.clone()),
                    None,
                ) else {
                    return Type::Error;
                };
                self.typed
                    .calls
                    .insert(call.span, CallKind::ListMethod(method));
                self.call_raises(call, callee, raises, true);
                acc
            }
        }
    }

    /// Check `arg` as `method`'s function, called with `params`. `ret` is
    /// the result it must have (`None`: any; then `ret_hint` guides a
    /// lambda's body only). Returns its result type and what it raises.
    fn callback(
        &mut self,
        method: &str,
        arg: &Expr,
        params: Vec<Type>,
        ret: Option<Type>,
        ret_hint: Option<Type>,
    ) -> Option<(Type, Vec<Type>)> {
        let is_lambda = matches!(strip_parens(arg).kind, ExprKind::Lambda(_));
        let hint = if params.iter().any(Type::is_error) {
            Type::Error
        } else {
            let r = ret.clone().or(ret_hint).unwrap_or(Type::Error);
            Type::func(params.clone(), r, vec![Type::Error])
        };
        let t = self.synth_with(arg, hint);
        match &t {
            Type::Error => None,
            Type::Fn {
                params: ps,
                ret: r,
                raises,
            } => {
                if is_lambda {
                    return Some(((**r).clone(), raises.clone()));
                }
                let shown = self.short(arg, "this function");
                if ps.len() != params.len() {
                    let k = params.len();
                    self.err(Diagnostic::error(
                        arg.span,
                        format!(
                            "`{method}` calls its function with {k} argument{}, but `{shown}` takes {}",
                            if k == 1 { "" } else { "s" },
                            ps.len()
                        ),
                    ));
                    return None;
                }
                for (p, want) in ps.iter().zip(&params) {
                    if !same(p, want) {
                        self.err(Diagnostic::error(
                            arg.span,
                            format!(
                                "`{method}` calls this function with a `{want}`, but it takes a `{p}`"
                            ),
                        ));
                        return None;
                    }
                }
                if let Some(want) = &ret {
                    if !same(r, want) {
                        self.err(
                            Diagnostic::error(
                                arg.span,
                                format!(
                                    "`{method}` needs a function that returns `{want}`, but this one returns `{r}`"
                                ),
                            )
                            .with_note("wrap it in a lambda to convert: `fn(x) => f(x)`"),
                        );
                        return None;
                    }
                }
                Some(((**r).clone(), raises.clone()))
            }
            Type::Optional(inner) if matches!(**inner, Type::Fn { .. }) => {
                self.might_be_none(arg, &t);
                None
            }
            _ => {
                self.err(
                    Diagnostic::error(
                        arg.span,
                        format!("`{method}` takes a function, but this is `{t}`"),
                    )
                    .with_note(format!("write a lambda, as in `xs.{method}(fn(x) => ...)`")),
                );
                None
            }
        }
    }
}

/// Whether `fold`'s `init` needs the expected type to have one: an empty
/// list literal or `None`.
fn needs_context(init: &Expr) -> bool {
    is_empty_list(init) || matches!(strip_parens(init).kind, ExprKind::None)
}
