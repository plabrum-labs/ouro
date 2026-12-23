//! List literals, indexing, slicing and comprehensions. The methods are in
//! `core`'s `record list`.

use crate::constructs::operators::UnaryOp;
use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Checker<'_> {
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
            v::Target::Discard(_) | v::Target::Hole(_) => {}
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
        let hook = (!b.is_error() && !b.is_optional())
            .then(|| self.record_operator(Known::Slice, e.span(), &b))
            .flatten();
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
        if let Some(args) = hook {
            return args.into_iter().next().unwrap_or(Type::Error);
        }
        match &b {
            Type::Error => b,
            Type::Optional(inner)
                if matches!(**inner, Type::List(_)) || self.typed.is_str(inner) =>
            {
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
        if !b.is_error() && !b.is_optional() {
            if let Some(args) = self.record_operator(Known::Index, e.span(), &b) {
                if let Type::Dict(k, _) = &b {
                    self.require_key(index.span(), k);
                }
                let [key, result] = &args[..] else {
                    self.synth(index);
                    return Type::Error;
                };
                let param = ParamSig {
                    name: "index".into(),
                    span: None,
                    ty: key.clone(),
                };
                self.check(
                    index,
                    key,
                    &Ctx::Arg {
                        func: "an index",
                        param: &param,
                    },
                );
                return result.clone();
            }
        }
        match &b {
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
            Type::Optional(inner)
                if matches!(**inner, Type::List(_) | Type::Dict(..))
                    || self.typed.is_str(inner) =>
            {
                self.synth(index);
                self.might_be_none(base, &b);
                Type::Error
            }
            _ => {
                self.synth(index);
                self.err(
                    Diagnostic::error(e.span(), format!("{} value can't be indexed", article(&b)))
                        .with_note("only lists, dicts and strings can be indexed, as in `xs[0]`"),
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
}
