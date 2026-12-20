//! The methods of `list[T]`: `map`, `filter`, `fold`, `sorted`, `any`, `all`
//! and `find`.

use crate::constructs::operators::UnaryOp;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::resolve::Builtin;
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Checker<'_> {
    /// Whether values of `t` have a sort-key order: `int`, `float`, `str`,
    /// `Date`, `DateTime`, a record that wraps an `int`, `float` or `str`, and tuples of
    /// those.
    pub(crate) fn is_ord(&self, t: &Type) -> bool {
        match t {
            Type::Str | Type::Date | Type::DateTime | Type::Error => true,
            Type::Tuple(ts) => ts.iter().all(|t| self.is_ord(t)),
            Type::Named(..) => match self.typed.erase(t) {
                Type::Rust(n, _) => crate::constructs::rust::is_ord(&n),
                e => matches!(e, Type::Str | Type::Error),
            },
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
            Type::Param(..) => "a type parameter isn't ordered; pass a `key` that returns an `int`, `float`, `str`, `Date` or `DateTime`".into(),
            Type::Optional(_) => "an optional isn't ordered; handle `None` in the key, as in `key=fn(x) => x.n if x.n is not None else 0`".into(),
            _ => "keys can be `int`, `float`, `str`, `Date`, `DateTime`, or tuples of those (compared item by item)".into(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn list_method(
        &mut self,
        call: v::Expr,
        callee: v::Expr,
        base: v::Expr,
        elem: &Type,
        name: v::Name,
        args: &[v::Arg],
        hint: Option<Type>,
    ) -> Type {
        let n = name.text();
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
                    Diagnostic::error(name.span(), format!("{} has no method `{n}`", article(&bt)))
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
                if let Some(a) = args.iter().find(|a| a.name().is_some()) {
                    bad_shape(
                        self,
                        a.name().unwrap().span(),
                        format!("`{n}` doesn't take keyword arguments"),
                        None,
                    );
                    return Type::Error;
                }
                if args.len() != 1 {
                    let at = args.get(1).map_or(call.span(), |a| a.span());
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
                if let Some(a) = args.iter().find(|a| a.name().is_some()) {
                    bad_shape(
                        self,
                        a.name().unwrap().span(),
                        "`fold` doesn't take keyword arguments".into(),
                        None,
                    );
                    return Type::Error;
                }
                if args.len() != 2 {
                    let at = args.get(2).map_or(call.span(), |a| a.span());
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
                if let Some(a) = args.iter().find(|a| a.name().is_none()) {
                    bad_shape(
                        self,
                        a.span(),
                        "`sorted` takes its key by name: `xs.sorted(key=...)`".into(),
                        None,
                    );
                    return Type::Error;
                }
                if let Some(a) = args
                    .iter()
                    .find(|a| a.name().is_some_and(|k| k.text() != "key"))
                {
                    let kw = a.name().unwrap();
                    let note = (kw.text() == "reverse").then(|| {
                        "there is no `reverse=`; to sort from largest to smallest, negate a number key: `key=fn(x) => -x.n`".to_string()
                    });
                    bad_shape(
                        self,
                        kw.span(),
                        format!("`sorted` has no parameter named `{}`", kw.text()),
                        note,
                    );
                    return Type::Error;
                }
                if args.len() > 1 {
                    bad_shape(self, args[1].span(), "`key` is given twice".into(), None);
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
                                call.span(),
                                format!("`sorted()` can't order `{elem}` values; pass `key=`"),
                            )
                            .with_note(note),
                        );
                        return Type::Error;
                    }
                    self.typed
                        .calls
                        .insert(call.span(), CallKind::ListMethod(ListMethod::Sorted));
                    return Type::List(Box::new(elem.clone()));
                }
                let Some((k, raises)) =
                    self.callback(n, args[0].value(), vec![elem.clone()], None, None)
                else {
                    return Type::Error;
                };
                if !self.is_ord(&k) {
                    let note = self.ord_note(&k);
                    self.err(
                        Diagnostic::error(
                            args[0].value().span(),
                            format!("`sorted` can't order keys of type `{k}`"),
                        )
                        .with_note(note),
                    );
                    return Type::Error;
                }
                self.typed
                    .calls
                    .insert(call.span(), CallKind::ListMethod(ListMethod::SortedBy));
                self.call_raises(call, callee, raises, true);
                Type::List(Box::new(elem.clone()))
            }
            ListMethod::Map => {
                let Some((u, raises)) =
                    self.callback(n, args[0].value(), vec![elem.clone()], None, list_elem)
                else {
                    return Type::Error;
                };
                self.typed
                    .calls
                    .insert(call.span(), CallKind::ListMethod(method));
                self.call_raises(call, callee, raises, true);
                Type::List(Box::new(u))
            }
            ListMethod::Filter | ListMethod::Any | ListMethod::All | ListMethod::Find => {
                let Some((_, raises)) = self.callback(
                    n,
                    args[0].value(),
                    vec![elem.clone()],
                    Some(self.typed.bool()),
                    None,
                ) else {
                    return Type::Error;
                };
                self.typed
                    .calls
                    .insert(call.span(), CallKind::ListMethod(method));
                self.call_raises(call, callee, raises, true);
                match method {
                    ListMethod::Filter => Type::List(Box::new(elem.clone())),
                    ListMethod::Find => optional(elem.clone()),
                    _ => self.typed.bool(),
                }
            }
            ListMethod::Fold => {
                let init = args[0].value();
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
                    args[1].value(),
                    vec![acc.clone(), elem.clone()],
                    Some(acc.clone()),
                    None,
                ) else {
                    return Type::Error;
                };
                self.typed
                    .calls
                    .insert(call.span(), CallKind::ListMethod(method));
                self.call_raises(call, callee, raises, true);
                acc
            }
        }
    }

    /// Check `arg` as `method`'s function, called with `params`. `ret` is
    /// the result it must have (`None`: any; then `ret_hint` guides a
    /// lambda's body only). Returns its result type and what it raises.
    pub(crate) fn callback(
        &mut self,
        method: &str,
        arg: v::Expr,
        params: Vec<Type>,
        ret: Option<Type>,
        ret_hint: Option<Type>,
    ) -> Option<(Type, Vec<Type>)> {
        let is_lambda = matches!(strip_parens(arg), v::Expr::Lambda(_));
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
                ..
            } => {
                if is_lambda {
                    return Some(((**r).clone(), raises.clone()));
                }
                let shown = self.short(arg, "this function");
                if ps.len() != params.len() {
                    let k = params.len();
                    self.err(Diagnostic::error(
                        arg.span(),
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
                            arg.span(),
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
                                arg.span(),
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
                        arg.span(),
                        format!("`{method}` takes a function, but this is `{t}`"),
                    )
                    .with_note(format!("write a lambda, as in `xs.{method}(fn(x) => ...)`")),
                );
                None
            }
        }
    }

    /// Check a comprehension's clauses in order: each `for` binds its name
    /// to the element type of its list, and each `if` narrows what follows
    /// it. Returns the narrowing mark to truncate to after the element.
    pub(crate) fn clauses<'c>(&mut self, clauses: impl Iterator<Item = v::Clause<'c>>) -> usize {
        let mark = self.narrow.len();
        for c in clauses {
            match c {
                v::Clause::CompFor(f) => {
                    let (target, iter) = (f.target(), f.iter());
                    let t = self.synth(iter);
                    let elem = self.comp_elem(iter, &t);
                    self.bind_types(target, elem);
                }
                v::Clause::CompIf(i) => {
                    let cond = i.cond();
                    self.condition(cond);
                    let (when_true, _) = self.facts(cond);
                    self.narrow.extend(when_true);
                }
            }
        }
        mark
    }

    /// The element type of what a comprehension's `for` goes through: a list,
    /// or a type that implements `Iterable`.
    fn comp_elem(&mut self, iter: v::Expr, t: &Type) -> Type {
        match t {
            Type::List(elem) => return (**elem).clone(),
            Type::Error => return Type::Error,
            Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                self.might_be_none(iter, t);
                return Type::Error;
            }
            _ => {}
        }
        if let Some((contract, args)) = self.known_impl(Known::Iterable, t) {
            let elem = args.first().cloned().unwrap_or(Type::Error);
            self.typed.iterables.insert(
                iter.span(),
                OperatorCall {
                    contract,
                    args,
                    hook: Known::Iterable.hook(),
                },
            );
            return elem;
        }
        let mut d = Diagnostic::error(
            iter.span(),
            format!(
                "a comprehension's `for` goes through a list or an `Iterable`, but this is `{t}`"
            ),
        );
        if self.typed.is_int(t) {
            let n = self.short(iter, "n");
            d = d.with_note(format!(
                "for the numbers from 0 up to {n}, write `range({n})`"
            ));
        }
        self.err(d);
        Type::Error
    }

    /// Give the names `target` binds the types of the parts of `t`. A tuple
    /// target takes a tuple of the same length apart.
    pub(crate) fn bind_types(&mut self, target: v::Target, t: Type) {
        match target {
            v::Target::Name(ident) => {
                if let Some(&id) = self.typed.res.bindings.get(&ident.span()) {
                    self.typed.local_types[id.0 as usize] = t;
                }
            }
            v::Target::Discard(_) => {}
            v::Target::Targets(ts) => match &t {
                Type::Tuple(parts) if parts.len() == ts.items().len() => {
                    for (item, part) in ts.items().zip(parts) {
                        self.bind_types(item, part.clone());
                    }
                }
                Type::Tuple(parts) => self.err(Diagnostic::error(
                    ts.span(),
                    format!(
                        "this binds {} names, but the tuple has {} parts",
                        ts.items().len(),
                        parts.len()
                    ),
                )),
                Type::Error => {}
                _ => self.err(
                    Diagnostic::error(
                        ts.span(),
                        format!("only a tuple can be taken apart, but this is `{t}`"),
                    )
                    .with_note("a tuple target like `a, b` needs a tuple on the right"),
                ),
            },
        }
    }

    /// `xs[lo:hi]` on a list or a `str`: the same type, and never `None`,
    /// since bounds outside the value clamp to it.
    pub(crate) fn slice(
        &mut self,
        e: v::Expr,
        base: v::Expr,
        lo: Option<v::Expr>,
        hi: Option<v::Expr>,
    ) -> Type {
        let b = self.synth(base);
        for bound in lo.into_iter().chain(hi) {
            self.check(bound, &self.typed.int(), &Ctx::Index);
            if let v::Expr::Unary(u) = strip_parens(bound) {
                if unary_op(u) == UnaryOp::Neg
                    && matches!(strip_parens(u.operand()), v::Expr::Int(_))
                {
                    let x = self.short(base, "xs");
                    self.err(
                        Diagnostic::error(bound.span(), "a slice bound can't be negative")
                            .with_note(format!(
                                "there is no negative indexing; count from the end with `{x}[len({x}) - n:]`"
                            )),
                    );
                }
            }
        }
        match &b {
            Type::List(_) | Type::Str | Type::Error => b,
            Type::Optional(inner) if matches!(**inner, Type::List(_) | Type::Str) => {
                self.might_be_none(base, &b);
                Type::Error
            }
            _ => {
                self.err(
                    Diagnostic::error(e.span(), format!("{} value can't be sliced", article(&b)))
                        .with_note("only lists and strings can be sliced, as in `xs[1:]`"),
                );
                Type::Error
            }
        }
    }

    pub(crate) fn index(&mut self, e: v::Expr, base: v::Expr, index: v::Expr) -> Type {
        let b = self.synth(base);
        match &b {
            Type::List(t) => {
                self.check(index, &self.typed.int(), &Ctx::Index);
                optional((**t).clone())
            }
            Type::Dict(k, v) => self.dict_index(index, k, v),
            Type::Error => {
                self.synth(index);
                Type::Error
            }
            Type::Tuple(ts) => {
                self.synth(index);
                let names: Vec<String> = (0..ts.len()).map(|i| format!("x{i}")).collect();
                let t = self.short(base, "t");
                self.err(
                    Diagnostic::error(e.span(), "a tuple's elements can't be read by index")
                        .with_primary_label(format!("this is `{b}`"))
                        .with_note(format!(
                            "take the tuple apart with `{}= {t}`, or with `match {t}:` and `case ({}):`",
                            names.join(", ") + " ",
                            names.join(", ")
                        )),
                );
                Type::Error
            }
            Type::Optional(inner) if matches!(**inner, Type::List(_) | Type::Dict(..)) => {
                self.synth(index);
                self.might_be_none(base, &b);
                Type::Error
            }
            Type::Str => {
                self.synth(index);
                self.err(
                    Diagnostic::error(e.span(), "indexing a `str` isn't supported yet")
                        .with_note("take a piece with a slice, as in `s[1:2]`"),
                );
                Type::Error
            }
            _ => {
                self.synth(index);
                self.err(
                    Diagnostic::error(e.span(), format!("{} value can't be indexed", article(&b)))
                        .with_note("only lists and dicts can be indexed, as in `xs[0]`"),
                );
                Type::Error
            }
        }
    }

    /// A list literal: its elements must join into one type. An empty `[]`
    /// element takes the type of the others.
    pub(crate) fn list(&mut self, e: v::Expr, items: &[v::Expr]) -> Type {
        // What the context expects of the elements, if it says.
        let elem_hint = match &self.cur_hint {
            Some(Type::List(h)) if !h.is_error() => Some((**h).clone()),
            _ => None,
        };
        let Some(first) = items.iter().position(|&i| !is_empty_list(i)) else {
            if items.is_empty() {
                // Where an unknown type is expected (a call whose
                // definition failed to parse) there's nothing to ask for.
                if matches!(self.cur_hint, Some(Type::Error)) {
                    return Type::Error;
                }
                self.err(
                    Diagnostic::error(e.span(), "this empty list needs a type")
                        .with_note("an empty list's element type must come from where it is used; add an annotation, as in `xs: list[int] = []`"),
                );
            } else {
                // `[[], []]`: report the first inner one.
                self.list(items[0], &[]);
            }
            return Type::Error;
        };
        let mut acc = self.item_type(items[first], &elem_hint);
        let mut tys = vec![Type::Error; items.len()];
        tys[first] = acc.clone();
        for (i, &item) in items.iter().enumerate() {
            if i == first || is_empty_list(item) {
                continue;
            }
            let t = self.item_type(item, &elem_hint);
            match join(&acc, &t) {
                Some(j) => acc = j,
                None => {
                    self.err(
                        Diagnostic::error(
                            item.span(),
                            format!("a list's elements must have one type, but this list mixes `{acc}` and `{t}`"),
                        )
                        .with_primary_label(format!("this is `{t}`"))
                        .with_label(items[first].span(), format!("this is `{acc}`"))
                        .with_note("to group values of different types, use a tuple, as in `(1, \"a\")`"),
                    );
                    return Type::Error;
                }
            }
            tys[i] = t;
        }
        if acc.is_error() {
            return Type::Error;
        }
        for (&item, t) in items.iter().zip(&tys) {
            if is_empty_list(item) {
                self.synth_hinted(item, &acc);
            } else if matches!(item, v::Expr::Spread(_)) {
                if *t != acc && !t.is_error() {
                    self.err(
                        Diagnostic::error(
                            item.span(),
                            format!("this spreads `list[{t}]` into a `list[{acc}]`"),
                        )
                        .with_note("a spread must be a list of the list literal's element type"),
                    );
                    return Type::Error;
                }
            } else if *t != acc {
                self.typed.coercions.insert(item.span(), acc.clone());
            }
        }
        Type::List(Box::new(acc))
    }

    fn item_type(&mut self, item: v::Expr, hint: &Option<Type>) -> Type {
        let v::Expr::Spread(s) = item else {
            return match hint {
                Some(h) => self.synth_with(item, h.clone()),
                None => self.synth(item),
            };
        };
        let inner = s.inner();
        let t = match hint {
            Some(h) => self.synth_with(inner, Type::List(Box::new(h.clone()))),
            None => self.synth(inner),
        };
        match t {
            Type::List(elem) => *elem,
            Type::Error => Type::Error,
            other => {
                self.err(
                    Diagnostic::error(inner.span(), format!("`*` needs a list, found `{other}`"))
                        .with_primary_label(format!("this is `{other}`")),
                );
                Type::Error
            }
        }
    }

    /// `sum`, `max`, `min`: one list argument whose element type is in
    /// `allowed`. Returns the element type, or `Error` after reporting.
    pub(crate) fn list_of(
        &mut self,
        call: v::Expr,
        b: Builtin,
        args: &[v::Arg],
        allowed: &[Type],
    ) -> Type {
        let name = b.name();
        let Some(arg) = self.one_arg(call, name, args) else {
            return Type::Error;
        };
        let t = self.synth(arg);
        match &t {
            Type::Error => Type::Error,
            Type::List(elem) if allowed.contains(elem) => (**elem).clone(),
            Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                self.might_be_none(arg, &t);
                Type::Error
            }
            _ => {
                let kinds: Vec<String> = allowed.iter().map(|a| format!("`list[{a}]`")).collect();
                let kinds = match kinds.as_slice() {
                    [a, b] => format!("{a} and {b}"),
                    [init @ .., last] => format!("{}, and {last}", init.join(", ")),
                    [] => unreachable!(),
                };
                let mut d =
                    Diagnostic::error(arg.span(), format!("`{name}` works on {kinds}, not `{t}`"))
                        .with_primary_label(format!("this is `{t}`"));
                if let Type::List(elem) = &t {
                    if elem.is_optional() && allowed.contains(elem.without_none()) {
                        d = d.with_note(
                            "leave out the `None`s first: `[x for x in xs if x is not None]`",
                        );
                    }
                }
                self.err(d);
                Type::Error
            }
        }
    }
}

/// Whether `fold`'s `init` needs the expected type to have one: an empty
/// list literal or `None`.
fn needs_context(init: v::Expr) -> bool {
    is_empty_list(init) || matches!(strip_parens(init), v::Expr::NoneLit(_))
}
