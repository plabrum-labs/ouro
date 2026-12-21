use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

/// The key and the value of a dict literal's pair node.
pub(crate) fn pair_parts(pair: v::Expr) -> (v::Expr, v::Expr) {
    match pair {
        v::Expr::Tuple(kv) if kv.items().len() == 2 => {
            let mut it = kv.items();
            (it.next().unwrap(), it.next().unwrap())
        }
        _ => unreachable!("a dict's pair is a tuple of two"),
    }
}

impl Checker<'_> {
    /// Keys are looked up with `==`, so their type must be `Eq`.
    pub(crate) fn require_key(&mut self, at: Span, key: &Type) {
        if key.is_error() || self.typed.is_eq(key) {
            return;
        }
        let note = if self.contains_float(key) {
            "`float` values can't be compared for equality, because `nan == nan` is false, so they can't be keys".to_string()
        } else if matches!(key.without_none(), Type::Named(id, ..) if self.typed.record(*id).is_some() || self.typed.enum_info(*id).is_some())
        {
            "add `implements Eq` to the type to use it as a key".to_string()
        } else if key.has_params() {
            "a generic key type must be declared `Eq`, as in `def f[K: Eq, V](d: dict[K, V])`"
                .to_string()
        } else {
            "keys can be `int`, `str`, `bool`, `Date`, `DateTime`, tuples and lists of them, and records and enums that are `Eq`".to_string()
        };
        self.err(
            Diagnostic::error(at, format!("dict keys must be `Eq`, but `{key}` isn't"))
                .with_note(note),
        );
    }

    /// Check a dict literal or comprehension's pair against `dict[k, v]`.
    pub(crate) fn check_pair(&mut self, pair: v::Expr, k: &Type, v: &Type, ctx: &Ctx) {
        let (key, value) = pair_parts(pair);
        self.check(key, k, ctx);
        self.check(value, v, ctx);
        self.typed
            .expr_types
            .insert(pair.span(), Type::Tuple(vec![k.clone(), v.clone()]));
    }

    /// A dict literal whose type isn't given: the keys join into one type,
    /// and so do the values.
    pub(crate) fn dict_literal(&mut self, e: v::Expr, items: &[v::Expr]) -> Type {
        let hint = match &self.cur_hint {
            Some(Type::Dict(k, v)) if !k.has_error() && !v.has_error() => {
                Some(((**k).clone(), (**v).clone()))
            }
            _ => None,
        };
        if items.is_empty() {
            if let Some((k, v)) = hint {
                return Type::Dict(Box::new(k), Box::new(v));
            }
            if !matches!(self.cur_hint, Some(Type::Error)) {
                self.err(
                    Diagnostic::error(e.span(), "this empty dict needs a type").with_note(
                        "an empty dict's types must come from where it is used; add an annotation, as in `d: dict[str, int] = {}`",
                    ),
                );
            }
            return Type::Error;
        }
        let mut kt: Option<Type> = None;
        let mut vt: Option<Type> = None;
        let mut tys = Vec::new();
        for item in items {
            let (key, value) = pair_parts(*item);
            let k = match &hint {
                Some((h, _)) => self.synth_with(key, h.clone()),
                None => self.synth(key),
            };
            let v = match &hint {
                Some((_, h)) => self.synth_with(value, h.clone()),
                None => self.synth(value),
            };
            for (acc, t, at, what) in [
                (&mut kt, &k, key.span(), "keys"),
                (&mut vt, &v, value.span(), "values"),
            ] {
                *acc = match acc.take() {
                    None => Some(t.clone()),
                    Some(a) => match join(&a, t) {
                        Some(j) => Some(j),
                        None => {
                            self.err(
                                Diagnostic::error(
                                    at,
                                    format!("a dict's {what} must have one type, but this dict mixes `{a}` and `{t}`"),
                                )
                                .with_primary_label(format!("this is `{t}`"))
                                .with_note("to group values of different types, use a record or an enum"),
                            );
                            return Type::Error;
                        }
                    },
                };
            }
            tys.push((k, v));
        }
        let (kt, vt) = (kt.expect("not empty"), vt.expect("not empty"));
        if kt.is_error() || vt.is_error() {
            return Type::Error;
        }
        for (item, (k, v)) in items.iter().zip(&tys) {
            let (key, value) = pair_parts(*item);
            if *k != kt {
                self.typed.coercions.insert(key.span(), kt.clone());
            }
            if *v != vt {
                self.typed.coercions.insert(value.span(), vt.clone());
            }
            self.typed
                .expr_types
                .insert(item.span(), Type::Tuple(vec![kt.clone(), vt.clone()]));
        }
        self.require_key(pair_parts(items[0]).0.span(), &kt);
        Type::Dict(Box::new(kt), Box::new(vt))
    }

    /// `{k: v for x in xs}` with no expected type.
    pub(crate) fn dict_comprehension<'c>(
        &mut self,
        elem: v::Expr,
        clauses: impl Iterator<Item = v::Clause<'c>>,
    ) -> Type {
        let mark = self.clauses(clauses);
        let t = self.synth(elem);
        self.narrow.truncate(mark);
        match t {
            Type::Tuple(kv) if kv.len() == 2 => {
                let mut it = kv.into_iter();
                let (k, v) = (it.next().expect("two"), it.next().expect("two"));
                self.require_key(elem.span(), &k);
                Type::Dict(Box::new(k), Box::new(v))
            }
            _ => Type::Error,
        }
    }
}
