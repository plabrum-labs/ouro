use super::*;

impl Checker<'_> {
    // ----- expressions ----------------------------------------------------

    /// Check `e` against `expected`, recording a coercion where a subtype
    /// is used at a wider type.
    pub(crate) fn check(&mut self, e: &Expr, expected: &Type, ctx: &Ctx) {
        let logic = crate::constructs::macros::check::logic_of(e, &self.typed.res.expansions);
        if let (
            None,
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            },
        ) = (logic, &e.kind)
        {
            self.condition(cond);
            let (t, f) = self.facts(cond);
            let mark = self.narrow.len();
            self.narrow.extend(t);
            self.check(then, expected, ctx);
            self.narrow.truncate(mark);
            self.narrow.extend(f);
            self.check(otherwise, expected, ctx);
            self.narrow.truncate(mark);
            self.typed.expr_types.insert(e.span, expected.clone());
            return;
        }
        if let Some(t) = self.check_container(e, expected, ctx) {
            self.typed.expr_types.insert(e.span, t.clone());
            self.expect(e, &t, expected, ctx);
            return;
        }
        self.hint = Some(expected.clone());
        let found = self.synth(e);
        self.hint = None;
        self.expect(e, &found, expected, ctx);
    }

    /// Check a list literal, comprehension or tuple (maybe in parentheses)
    /// against the list or tuple type inside `expected`, so each element is
    /// checked against its expected type: `xs: list[int | None] = [1]` and
    /// an empty `[]` get their types from the context. Returns the
    /// container's type, or `None` if `e` isn't one or `expected` doesn't
    /// fit its shape (then the caller synthesizes and reports a mismatch).
    pub(crate) fn check_container(&mut self, e: &Expr, expected: &Type, ctx: &Ctx) -> Option<Type> {
        let target = expected.without_none();
        match (&e.kind, target) {
            (ExprKind::Paren(inner), _) => {
                let t = self.check_container(inner, expected, ctx)?;
                self.typed.expr_types.insert(inner.span, t.clone());
                Some(t)
            }
            (ExprKind::List(items), Type::Error) if items.is_empty() => Some(Type::Error),
            (ExprKind::List(items), t) if items.is_empty() && !matches!(t, Type::List(_)) => {
                self.err(Diagnostic::error(
                    e.span,
                    format!("expected `{expected}`, found an empty list"),
                ));
                Some(Type::Error)
            }
            (ExprKind::List(items), Type::List(elem)) => {
                for item in items {
                    match &item.kind {
                        ExprKind::Spread(inner) => {
                            self.check(inner, target, ctx);
                        }
                        _ => {
                            self.check(item, elem, ctx);
                        }
                    }
                }
                Some(target.clone())
            }
            (ExprKind::Dict(items), Type::Error) if items.is_empty() => Some(Type::Error),
            (ExprKind::Dict(items), t) if items.is_empty() && !matches!(t, Type::Dict(..)) => {
                self.err(Diagnostic::error(
                    e.span,
                    format!("expected `{expected}`, found an empty dict"),
                ));
                Some(Type::Error)
            }
            (ExprKind::Dict(items), Type::Dict(k, v)) => {
                for item in items {
                    self.check_pair(item, k, v, ctx);
                }
                if let Some(first) = items.first() {
                    self.require_key(crate::constructs::dicts::pair_parts(first).0.span, k);
                }
                Some(target.clone())
            }
            (ExprKind::DictComp { elem, clauses }, Type::Dict(k, v)) => {
                let mark = self.clauses(clauses);
                self.check_pair(elem, k, v, ctx);
                self.narrow.truncate(mark);
                self.require_key(elem.span, k);
                Some(target.clone())
            }
            (ExprKind::Comprehension { elem, clauses }, Type::List(t)) => {
                let mark = self.clauses(clauses);
                self.check(elem, t, ctx);
                self.narrow.truncate(mark);
                Some(target.clone())
            }
            (ExprKind::Tuple(items), Type::Tuple(ts)) if items.len() == ts.len() => {
                for (item, t) in items.iter().zip(ts) {
                    self.check(item, t, ctx);
                }
                Some(target.clone())
            }
            _ => None,
        }
    }

    /// Synthesize `e` knowing the type it is expected to have, so a
    /// constructor inside it can infer its type arguments.
    pub(crate) fn synth_with(&mut self, e: &Expr, hint: Type) -> Type {
        self.hint = Some(hint);
        self.synth(e)
    }

    /// Synthesize `e`, but give an empty list literal the list type in
    /// `hint` (the other side of `+` or `==`, the other arm of a
    /// conditional expression) instead of asking for an annotation.
    pub(crate) fn synth_hinted(&mut self, e: &Expr, hint: &Type) -> Type {
        if is_empty_list(e) {
            if let t @ Type::List(_) = hint.without_none() {
                let t = t.clone();
                let mut x = e;
                loop {
                    self.typed.expr_types.insert(x.span, t.clone());
                    match &x.kind {
                        ExprKind::Paren(inner) => x = inner,
                        _ => break,
                    }
                }
                return t;
            }
        }
        self.synth_with(e, hint.clone())
    }

    /// Synthesize both sides of a binary operation; an empty list literal on
    /// one side takes its type from the other.
    pub(crate) fn synth_pair(&mut self, lhs: &Expr, rhs: &Expr) -> (Type, Type) {
        if is_empty_list(lhs) && !is_empty_list(rhs) {
            let rt = self.synth(rhs);
            let lt = self.synth_hinted(lhs, &rt);
            (lt, rt)
        } else {
            let lt = self.synth(lhs);
            let rt = self.synth_hinted(rhs, &lt);
            (lt, rt)
        }
    }

    pub(crate) fn expect(&mut self, e: &Expr, found: &Type, expected: &Type, ctx: &Ctx) {
        if is_subtype(found, expected) {
            if found != expected && !found.is_error() && !expected.is_error() {
                self.typed.coercions.insert(e.span, expected.clone());
            }
            return;
        }
        if let Type::Optional(inner) = found {
            if self.damaged && is_subtype(inner, expected) {
                return;
            }
        }
        let mut d = Diagnostic::error(e.span, format!("expected `{expected}`, found `{found}`"));
        match ctx {
            Ctx::Field { record, field } => {
                d = d
                    .with_primary_label(format!(
                        "field `{}` of `{record}` is `{expected}`",
                        field.name
                    ))
                    .with_label(field.span, "field declared here");
            }
            Ctx::Arg { func, param } => {
                d = d.with_primary_label(format!(
                    "argument `{}` of `{func}` must be `{expected}`",
                    param.name
                ));
                if let Some(span) = param.span {
                    d = d.with_label(span, "parameter declared here");
                }
            }
            Ctx::Return => {
                let f = self.func.as_ref().expect("in a function");
                d = d.with_primary_label(format!("`{}` returns `{expected}`", f.name));
                if let Some(span) = f.ret_span {
                    d = d.with_label(span, "return type declared here");
                }
            }
            Ctx::Yield => {
                let f = self.func.as_ref().expect("in a function");
                d = d.with_primary_label(format!("`{}` lends `{expected}`", f.name));
                if let Some(span) = f.ret_span {
                    d = d.with_label(span, "lent type declared here");
                }
            }
            Ctx::Annotation(span) => {
                d = d
                    .with_primary_label(format!("this is `{found}`"))
                    .with_label(*span, "expected because of this annotation");
            }
            Ctx::Index => d = d.with_primary_label("a list index must be an `int`"),
            Ctx::ValueArg { callee, index } => {
                d = d.with_primary_label(format!(
                    "argument {index} of `{callee}` must be `{expected}`"
                ));
            }
            Ctx::LambdaBody { ret_span } => {
                d = d.with_primary_label(format!("the lambda must return `{expected}`"));
                if let Some(span) = ret_span {
                    d = d.with_label(*span, "return type declared here");
                }
            }
        }
        if let Type::Optional(inner) = found {
            if is_subtype(inner, expected) {
                if let Some(id) = self.unhandled_let(e) {
                    if self.none_reported.contains(&id) {
                        return;
                    }
                    d = self.unhandled_binding(d, id, found);
                } else {
                    d = d.with_note(format!(
                        "{} might be `None`; {}",
                        self.describe(e),
                        self.maybe_none_note(e)
                    ));
                }
            }
        }
        if let Some(conv) = conversion(found, expected) {
            d = d.with_note(format!(
                "Ouro doesn't convert between `int` and `float` automatically; write `{conv}({})`",
                self.short(e, "...")
            ));
        }
        if let Some(note) = self.nominal_note(e, found, expected) {
            d = d.with_note(note);
        }
        self.err(d);
    }

    /// Why a record isn't accepted for another type, and how to convert
    /// when there is a way.
    pub(crate) fn nominal_note(&self, e: &Expr, found: &Type, expected: &Type) -> Option<String> {
        let expected = expected.without_none();
        let wrapper = |t: &Type| match t {
            Type::Named(id, ..) => self
                .typed
                .wrapped_base(*id)
                .map(|b| (t.message_name().unwrap_or_default(), b)),
            _ => None,
        };
        let record = |t: &Type| match t {
            Type::Named(id, ..) if self.typed.record(*id).is_some() => t.message_name(),
            _ => None,
        };
        let s = self.short(e, "...");
        if let (Some(a), Some(b)) = (record(found), record(expected)) {
            return Some(format!(
                "`{a}` and `{b}` are different records, even if their fields are the same"
            ));
        }
        match (wrapper(found), wrapper(expected)) {
            (Some((a, base_a)), Some((b, base_b))) => {
                Some(if base_a == base_b {
                    format!("`{a}` and `{b}` are distinct types, even though both are based on `{base_a}`")
                } else {
                    format!("`{a}` and `{b}` are distinct types")
                })
            }
            (Some((a, base)), None) if is_subtype(base, expected) => Some(format!(
                "`{a}` is a distinct type based on `{base}`; unwrap it with `{s}.value`"
            )),
            (None, Some((b, base))) if is_subtype(found, base) => Some(format!(
                "`{b}` is a distinct type based on `{base}`; wrap the value with `{b}({s})`"
            )),
            _ => None,
        }
    }

    /// Synthesize the type of `e` and record it.
    pub(crate) fn synth(&mut self, e: &Expr) -> Type {
        self.cur_hint = self.hint.take();
        let t = self.synth_inner(e);
        self.typed.expr_types.insert(e.span, t.clone());
        t
    }

    pub(crate) fn synth_inner(&mut self, e: &Expr) -> Type {
        match &e.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Str(_) => Type::Str,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::None => Type::None,
            ExprKind::Error => Type::Error,
            ExprKind::Spread(inner) => {
                self.synth(inner);
                self.err(Diagnostic::error(
                    e.span,
                    "`*` spreads a list inside a list literal, as in `[a, *xs]`",
                ));
                Type::Error
            }
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(x, spec) = p {
                        let t = self.synth(x);
                        if !self.typed.is_printable(&t) {
                            let d = Diagnostic::error(
                                x.span,
                                format!("{} value can't be formatted in an f-string", article(&t)),
                            ).with_note("f-strings can format `int`, `float`, `bool`, `str`, and optionals of those");
                            let d = self.with_value_note(d, x, &t);
                            self.err(d);
                        } else if let Some(spec) = spec {
                            self.format_spec(x, &t, spec);
                        }
                    }
                }
                Type::Str
            }
            ExprKind::Name(name) => self.name(e, name),
            ExprKind::Lambda(l) => self.lambda(e, l),
            ExprKind::Paren(inner) => self.synth(inner),
            ExprKind::Call { func, args } => self.call(e, func, args),
            ExprKind::Field { base, name } => {
                if let Some(t) = self.column_ref(e) {
                    return t;
                }
                if self.typed.res.uses.contains_key(&e.span) {
                    self.name(e, &name.name)
                } else {
                    self.field(e, base, name)
                }
            }
            ExprKind::Index { base, index } => self.index(e, base, index),
            ExprKind::Slice { base, lo, hi } => self.slice(e, base, lo.as_deref(), hi.as_deref()),
            ExprKind::List(items) => self.list(e, items),
            ExprKind::Dict(items) => self.dict_literal(e, items),
            ExprKind::DictComp { elem, clauses } => self.dict_comprehension(elem, clauses),
            ExprKind::Tuple(items) => {
                let tys: Vec<Type> = items.iter().map(|i| self.synth(i)).collect();
                if tys.iter().any(Type::is_error) {
                    Type::Error
                } else {
                    Type::Tuple(tys)
                }
            }
            ExprKind::Comprehension { elem, clauses } => {
                let mark = self.clauses(clauses);
                let t = self.synth(elem);
                self.narrow.truncate(mark);
                if t.is_error() {
                    Type::Error
                } else {
                    Type::List(Box::new(t))
                }
            }
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => self.unary(*op, *op_span, operand),
            ExprKind::Binary {
                op,
                op_span,
                lhs,
                rhs,
            } => self.binary(*op, *op_span, lhs, rhs),
            ExprKind::Cond { .. } if self.logic_pending(e) => self.logic(e).unwrap_or(Type::Error),
            ExprKind::Quote(q) => self.quote_expr(q),
            ExprKind::Hole(_) => Type::Error,
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                self.condition(cond);
                let (t, f) = self.facts(cond);
                let mark = self.narrow.len();
                // An empty `[]` arm takes its type from the other arm.
                let then_first = !is_empty_list(then) || is_empty_list(otherwise);
                let arm = |c: &mut Self, which: bool, hint: &Type| {
                    c.narrow.truncate(mark);
                    c.narrow.extend(if which { t.clone() } else { f.clone() });
                    let ty = c.synth_hinted(if which { then } else { otherwise }, hint);
                    c.narrow.truncate(mark);
                    ty
                };
                let (a, b) = if then_first {
                    let a = arm(self, true, &Type::Error);
                    let b = arm(self, false, &a);
                    (a, b)
                } else {
                    let b = arm(self, false, &Type::Error);
                    let a = arm(self, true, &b);
                    (a, b)
                };
                match join(&a, &b) {
                    Some(j) => {
                        for (arm, t) in [(then, &a), (otherwise, &b)] {
                            if *t != j && !j.is_error() {
                                self.typed.coercions.insert(arm.span, j.clone());
                            }
                        }
                        j
                    }
                    None => {
                        self.err(
                            Diagnostic::error(
                                otherwise.span,
                                format!("the two branches of this conditional expression have different types, `{a}` and `{b}`"),
                            )
                            .with_primary_label(format!("this is `{b}`"))
                            .with_label(then.span, format!("this is `{a}`")),
                        );
                        Type::Error
                    }
                }
            }
        }
    }

    pub(crate) fn name(&mut self, e: &Expr, name: &str) -> Type {
        let span = e.span;
        match self.typed.res.uses.get(&span).copied() {
            None => Type::Error,
            Some(Res::Local(id)) => {
                if let Some(t) = self.narrowed(e) {
                    return t;
                }
                self.typed.local_types[id.0 as usize].clone()
            }
            Some(Res::Type(id)) => {
                let info = &self.typed.types[id.0 as usize];
                let d = match &info.kind {
                    // `X` is a value of its contract's type.
                    TypeKind::Impl(i) => {
                        return match i.contract {
                            Some(c) => Type::Named(
                                c,
                                self.typed.types[c.0 as usize].name.as_str().into(),
                                i.args.clone(),
                            ),
                            None => Type::Error,
                        };
                    }
                    // `Self` in a default hook is the current implementation.
                    TypeKind::Contract(_) if name == "Self" => {
                        let params = info
                            .params
                            .iter()
                            .map(|p| Type::Param(p.id, p.name.as_str().into()))
                            .collect();
                        return Type::Named(id, info.name.as_str().into(), params);
                    }
                    TypeKind::Contract(_) => {
                        Diagnostic::error(span, format!("`{name}` is a contract, not a value"))
                            .with_note("a contract's hooks are called on an implementation (`module` or `posting`) or on a value of the contract's type")
                    }
                    TypeKind::Record(_) if self.is_model_type(id) => Diagnostic::error(
                        span,
                        format!("`{name}` is a model, not a value"),
                    )
                    .with_note("a model's name is only the first argument of `session.add`"),
                    TypeKind::Record(r) => {
                        let how = if r.base.is_some() {
                            format!("wrap a value with `{name}(...)`")
                        } else {
                            format!("construct a value with `{name}(field=...)`")
                        };
                        Diagnostic::error(span, format!("`{name}` is a record type, not a value"))
                            .with_note(how)
                    }
                    TypeKind::Enum(_) => {
                        Diagnostic::error(span, format!("`{name}` is an enum, not a value"))
                            .with_note(format!("use one of its cases, as in `{name}.CaseName`"))
                    }
                    TypeKind::Alias { .. } => {
                        Diagnostic::error(span, format!("`{name}` is a type alias, not a value"))
                    }
                };
                self.err(d);
                Type::Error
            }
            Some(Res::Func(f)) => self.func_value(span, f, name),
            Some(Res::Value(f)) => self.value_type(f),
            Some(Res::Ctor(id, i)) => {
                let info = self.typed.enum_info(id).expect("an enum");
                let v = &info.variants[i];
                let fields: Vec<String> =
                    v.fields.iter().map(|f| format!("{}=...", f.name)).collect();
                self.err(
                    Diagnostic::error(
                        span,
                        format!("`{name}` has a payload, so it must be called"),
                    )
                    .with_note(format!("write `{name}({})`", fields.join(", "))),
                );
                Type::Error
            }
            Some(Res::Builtin(b @ (Builtin::Bool | Builtin::Date | Builtin::DateTime))) => {
                self.err(Diagnostic::error(
                    span,
                    format!("`{}` is a type, not a value", b.name()),
                ));
                Type::Error
            }
            Some(Res::Builtin(b)) => {
                self.err(
                    Diagnostic::error(
                        span,
                        format!("`{name}` is a {}, which can't be used as a value", b.kind()),
                    )
                    .with_note(format!("wrap it in a lambda: `fn(x) => {name}(x)`")),
                );
                Type::Error
            }
        }
    }

    /// The `x = <T | None>` binding `e` names, if it is one.
    pub(crate) fn unhandled_let(&self, e: &Expr) -> Option<LocalId> {
        let e = strip_parens(e);
        if !matches!(e.kind, ExprKind::Name(_)) {
            return None;
        }
        match self.typed.res.uses.get(&e.span)? {
            Res::Local(id)
                if self.typed.res.local(*id).kind == LocalKind::Let
                    && self.typed.local_types[id.0 as usize].is_optional()
                    && self.is_unannotated(self.typed.res.local(*id).span) =>
            {
                Some(*id)
            }
            _ => None,
        }
    }

    /// Whether the binding at `span` is a plain `x = e`: an annotated
    /// `x: T | None = e` chose its optional type on purpose.
    pub(crate) fn is_unannotated(&self, span: Span) -> bool {
        (self.srcs)(span.file)[span.end..]
            .trim_start_matches([' ', '\t'])
            .starts_with('=')
    }

    /// Marks the binding reported and treats it as handled from here on (the
    /// program doesn't compile anyway), so one forgotten `except:` is one error.
    pub(crate) fn unhandled_binding(&mut self, d: Diagnostic, id: LocalId, t: &Type) -> Diagnostic {
        self.none_reported.insert(id);
        let local = self.typed.res.local(id);
        let (span, name) = (local.span, local.name.clone());
        if let Type::Optional(inner) = t {
            self.typed.local_types[id.0 as usize] = (**inner).clone();
        }
        d.with_label(span, format!("`{name}` is `{t}` because of this binding"))
            .with_note("handle `None` with `except:` or an `is None` check")
    }

    pub(crate) fn might_be_none(&mut self, e: &Expr, t: &Type) {
        if self.damaged {
            return;
        }
        let what = self.describe(e);
        if let Some(id) = self.unhandled_let(e) {
            if self.none_reported.contains(&id) {
                return;
            }
            let d = Diagnostic::error(e.span, format!("{what} might be `None`"))
                .with_primary_label(format!("this is `{t}`"));
            let d = self.unhandled_binding(d, id, t);
            self.err(d);
            return;
        }
        self.err(
            Diagnostic::error(e.span, format!("{what} might be `None`"))
                .with_primary_label(format!("this is `{t}`"))
                .with_note(self.maybe_none_note(e)),
        );
    }

    // ----- lists and tuples -------------------------------------------------

    /// "doesn't take keyword arguments", with a pointer for Python's
    /// `max(xs, key=f)` habit.
    pub(crate) fn builtin_kwarg_error(name: &str, kw: &Ident) -> Diagnostic {
        let d = Diagnostic::error(
            kw.span,
            format!("`{name}(...)` doesn't take keyword arguments"),
        );
        if matches!(name, "max" | "min") && kw.name == "key" {
            d.with_note(format!(
                "to pick by a field, sort by it with `xs.sorted(key=fn(p) => p.age)`, or compute the field in a comprehension, e.g. `{name}([p.age for p in people])`"
            ))
        } else {
            d
        }
    }

    /// The single positional argument of a built-in that takes one, or
    /// `None` after reporting the problem (all arguments are synthesized).
    pub(crate) fn one_arg<'e>(
        &mut self,
        call: &Expr,
        name: &str,
        args: &'e [Arg],
    ) -> Option<&'e Expr> {
        if let Some(kw) = args.iter().find_map(|a| a.name.as_ref()) {
            self.synth_args(args);
            self.err(Self::builtin_kwarg_error(name, kw));
            return None;
        }
        match args {
            [arg] => Some(&arg.value),
            _ => {
                self.synth_args(args);
                let mut d = Diagnostic::error(
                    call.span,
                    format!("`{name}(...)` takes exactly one argument"),
                );
                if matches!(name, "max" | "min") && args.len() > 1 {
                    let items: Vec<String> =
                        args.iter().map(|a| self.short(&a.value, "...")).collect();
                    d = d.with_note(format!(
                        "`{name}` takes one list: write `{name}([{}])`",
                        items.join(", ")
                    ));
                }
                self.err(d);
                None
            }
        }
    }

    /// `min(a, b)` and `max(a, b)`: two values of the same orderable type.
    pub(crate) fn min_max_pair(&mut self, b: Builtin, args: &[Arg]) -> Type {
        let name = b.name();
        if let Some(kw) = args.iter().find_map(|a| a.name.as_ref()) {
            self.synth_args(args);
            self.err(Self::builtin_kwarg_error(name, kw));
            return Type::Error;
        }
        let (a, c) = (&args[0].value, &args[1].value);
        let (at, ct) = (self.synth(a), self.synth(c));
        if at.is_error() || ct.is_error() {
            return Type::Error;
        }
        for (side, t) in [(a, &at), (c, &ct)] {
            if t.is_optional() {
                self.might_be_none(side, t);
                return Type::Error;
            }
        }
        for (side, t) in [(a, &at), (c, &ct)] {
            if !matches!(t, Type::Int | Type::Float | Type::Str) {
                self.err(
                    Diagnostic::error(
                        side.span,
                        format!("`{name}` works on `int`, `float` and `str`, not `{t}`"),
                    )
                    .with_primary_label(format!("this is `{t}`")),
                );
                return Type::Error;
            }
        }
        if at == ct {
            return at;
        }
        if matches!(
            (&at, &ct),
            (Type::Int, Type::Float) | (Type::Float, Type::Int)
        ) {
            let (i, f) = if at == Type::Int { (a, c) } else { (c, a) };
            let (is, fs) = (self.short(i, "..."), self.short(f, "..."));
            self.err(
                Diagnostic::error(i.span, format!("can't mix `int` and `float` in `{name}`"))
                    .with_primary_label("this is `int`")
                    .with_label(f.span, "this is `float`")
                    .with_note(format!(
                        "Ouro doesn't convert between them automatically; write `float({is})`, or `int({fs})` to truncate"
                    )),
            );
        } else {
            self.err(
                Diagnostic::error(
                    c.span,
                    format!("`{name}` needs two values of the same type, not `{at}` and `{ct}`"),
                )
                .with_label(a.span, format!("this is `{at}`"))
                .with_primary_label(format!("this is `{ct}`")),
            );
        }
        Type::Error
    }
}
