use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::ParamSig;
use crate::pipeline::sema::typed::{CallKind, DictMethod};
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

    /// `d[k]`: the value, or `None` when the key is absent.
    pub(crate) fn dict_index(&mut self, index: v::Expr, k: &Type, v: &Type) -> Type {
        self.require_key(index.span(), k);
        let param = ParamSig {
            name: "key".into(),
            span: None,
            ty: k.clone(),
        };
        self.check(
            index,
            k,
            &Ctx::Arg {
                func: "a dict index",
                param: &param,
            },
        );
        optional(v.clone())
    }

    /// The methods of `dict[k, v]` (see [`DictMethod`]).
    pub(crate) fn dict_method(
        &mut self,
        call: v::Expr,
        base: v::Expr,
        bt: &Type,
        name: v::Name,
        args: &[v::Arg],
    ) -> Type {
        let Type::Dict(k, v) = bt else {
            unreachable!("a dict method on a dict")
        };
        let n = name.text();
        let Some(method) = DictMethod::from_name(n) else {
            let x = self.short(base, "d");
            let note = match n {
                "update" => format!("dicts are immutable; `{x} | other` returns the merged dict"),
                "pop" | "remove" | "clear" | "popitem" => {
                    format!("dicts are immutable; `{x}.without(k)` returns a dict without the key")
                }
                "setdefault" | "append" | "add" | "put" | "insert" => {
                    format!("dicts are immutable; `{x}.set(k, v)` returns a dict with the key set")
                }
                "has_key" | "contains" | "contains_key" => {
                    "to test for a key, write `k in d`".into()
                }
                "copy" => "dicts are immutable, so there is nothing to copy".into(),
                _ => "dicts have `get`, `set`, `without`, `keys`, `values` and `items`".into(),
            };
            self.err(
                Diagnostic::error(name.span(), format!("{} has no method `{n}`", article(bt)))
                    .with_note(note),
            );
            self.synth_args(args);
            return Type::Error;
        };
        let names = method.params();
        let want = names.len();
        let bad = if let Some(a) = args.iter().find(|a| a.name().is_some()) {
            Some((
                a.name().unwrap().span(),
                format!("`{n}` doesn't take keyword arguments"),
            ))
        } else if args.len() != want {
            let at = args.get(want).map_or(call.span(), |a| a.span());
            let were = if args.len() == 1 { "was" } else { "were" };
            Some((
                at,
                format!(
                    "`{n}` takes {want} argument{}, but {} {were} given",
                    if want == 1 { "" } else { "s" },
                    args.len()
                ),
            ))
        } else {
            None
        };
        if let Some((at, msg)) = bad {
            let mut d = Diagnostic::error(at, msg);
            if method == DictMethod::Get && args.len() == 2 {
                d = d.with_note("`get` returns `V | None`; for a default, check it: `x if x is not None else default`");
            }
            self.err(d);
            self.synth_args(args);
            return Type::Error;
        }
        if !matches!(
            method,
            DictMethod::Keys | DictMethod::Values | DictMethod::Items
        ) {
            self.require_key(name.span(), k);
        }
        for (a, pname) in args.iter().zip(names) {
            let ty = if *pname == "v" { v } else { k };
            let param = ParamSig {
                name: (*pname).into(),
                span: None,
                ty: (**ty).clone(),
            };
            self.check(
                a.value(),
                ty,
                &Ctx::Arg {
                    func: n,
                    param: &param,
                },
            );
        }
        self.typed
            .calls
            .insert(call.span(), CallKind::DictMethod(method));
        let (k, v) = ((**k).clone(), (**v).clone());
        match method {
            DictMethod::Get => optional(v),
            DictMethod::Set | DictMethod::Without => bt.clone(),
            DictMethod::Keys => Type::List(Box::new(k)),
            DictMethod::Values => Type::List(Box::new(v)),
            DictMethod::Items => Type::List(Box::new(Type::Tuple(vec![k, v]))),
        }
    }
}
