//! Exhaustiveness and reachability of `match`, by Maranget's usefulness
//! algorithm over constructors, `None`, booleans and literals.
//!
//! The checker turns each pattern into a [`TPat`] (a typed pattern with
//! names already resolved). This module works on the constructor skeleton
//! of those patterns ([`P`]): bindings and `as` are wildcards, an
//! or-pattern is a choice, and a pattern for the `T` of `T | None` is the
//! constructor [`Ctor::Some`] around it.
//!
//! - [`missing`] returns an example value no row matches, or `None` when the
//!   rows cover every value.
//! - [`useful`] says whether a pattern matches some value no earlier row
//!   does; an arm that isn't useful is unreachable.
//!
//! Guards count as possibly failing: the checker leaves guarded arms out of
//! the rows it passes to [`missing`] and to later arms' [`useful`] calls.

use crate::sema::check::{TypeInfo, TypeKind};
use crate::sema::resolve::LocalId;
use crate::sema::types::{DefId, Type, TypeParamId};

/// A constructor of a matchable type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ctor {
    /// Case `.1` of enum `.0`.
    Variant(DefId, usize),
    /// The one constructor of a record: all its fields.
    Record(DefId),
    /// `None`, of `T | None` (or of the type `None`).
    None,
    /// A value of `T` inside `T | None`; its one sub-pattern is for `T`.
    Some,
    Bool(bool),
    Int(i64),
    Str(String),
    /// The empty list.
    Nil,
    /// A non-empty list: its first element and the rest of the list. A list
    /// pattern `[a, b, *rest]` is `Cons(a, Cons(b, rest))`.
    Cons,
    /// A tuple of `.0` elements.
    Tuple(usize),
}

/// A checked pattern. `ty` is the type of the value it is matched against.
#[derive(Clone, Debug)]
pub struct TPat {
    pub kind: TPatKind,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub enum TPatKind {
    Wild,
    /// Binds the matched value.
    Bind(LocalId),
    /// A constructor with one sub-pattern per field (wildcards for fields
    /// the pattern doesn't mention).
    Ctor(Ctor, Vec<TPat>),
    Or(Vec<TPat>),
    /// `pattern as name`.
    As(Box<TPat>, LocalId),
}

impl TPat {
    pub fn wild(ty: Type) -> TPat {
        TPat {
            kind: TPatKind::Wild,
            ty,
        }
    }

    /// Whether every value this pattern matches is a `Some` (a non-`None`
    /// value of an optional type).
    pub fn always_some(&self) -> bool {
        match &self.kind {
            TPatKind::Ctor(Ctor::Some, _) => true,
            TPatKind::Or(alts) => alts.iter().all(TPat::always_some),
            TPatKind::As(inner, _) => inner.always_some(),
            _ => false,
        }
    }

    /// The pattern's constructor skeleton.
    pub fn skeleton(&self) -> P {
        match &self.kind {
            TPatKind::Wild | TPatKind::Bind(_) => P::Wild,
            TPatKind::Ctor(c, subs) => {
                P::Ctor(c.clone(), subs.iter().map(TPat::skeleton).collect())
            }
            TPatKind::Or(alts) => P::Or(alts.iter().map(TPat::skeleton).collect()),
            TPatKind::As(inner, _) => inner.skeleton(),
        }
    }
}

/// A pattern reduced to what exhaustiveness needs.
#[derive(Clone, Debug, PartialEq)]
pub enum P {
    Wild,
    Ctor(Ctor, Vec<P>),
    Or(Vec<P>),
}

/// An example value, for the "not handled" message.
#[derive(Clone, Debug)]
pub enum Ex {
    Wild,
    Ctor(Ctor, Vec<Ex>),
}

type Row = Vec<P>;

/// The declared types, for the constructors of enums and records.
pub struct Env<'a> {
    pub types: &'a [TypeInfo],
}

impl Env<'_> {
    /// Every constructor of `ty`, or `None` for a type whose values can't
    /// be listed (`int`, `str`, ...): there only a wildcard is exhaustive.
    fn all_ctors(&self, ty: &Type) -> Option<Vec<Ctor>> {
        match ty {
            Type::Optional(_) => Some(vec![Ctor::None, Ctor::Some]),
            Type::Bool => Some(vec![Ctor::Bool(false), Ctor::Bool(true)]),
            Type::None => Some(vec![Ctor::None]),
            Type::List(_) => Some(vec![Ctor::Nil, Ctor::Cons]),
            Type::Tuple(ts) => Some(vec![Ctor::Tuple(ts.len())]),
            Type::Named(id, ..) => match &self.types[id.0 as usize].kind {
                TypeKind::Enum(e) => Some(
                    (0..e.variants.len())
                        .map(|i| Ctor::Variant(*id, i))
                        .collect(),
                ),
                TypeKind::Record(r) if r.base.is_none() => Some(vec![Ctor::Record(*id)]),
                _ => None,
            },
            _ => None,
        }
    }

    /// The types of `ctor`'s sub-patterns, when it matches a value of `ty`.
    fn field_types(&self, ctor: &Ctor, ty: &Type) -> Vec<Type> {
        match ctor {
            Ctor::Variant(id, i) => {
                let map = self.instance(*id, ty);
                match &self.types[id.0 as usize].kind {
                    TypeKind::Enum(e) => e.variants[*i]
                        .fields
                        .iter()
                        .map(|f| f.ty.subst(&map))
                        .collect(),
                    _ => Vec::new(),
                }
            }
            Ctor::Record(id) => {
                let map = self.instance(*id, ty);
                match &self.types[id.0 as usize].kind {
                    TypeKind::Record(r) => r.fields.iter().map(|f| f.ty.subst(&map)).collect(),
                    _ => Vec::new(),
                }
            }
            Ctor::Some => vec![ty.without_none().clone()],
            Ctor::Cons => match ty {
                Type::List(t) => vec![(**t).clone(), ty.clone()],
                _ => Vec::new(),
            },
            Ctor::Tuple(_) => match ty {
                Type::Tuple(ts) => ts.clone(),
                _ => Vec::new(),
            },
            Ctor::None | Ctor::Bool(_) | Ctor::Int(_) | Ctor::Str(_) | Ctor::Nil => Vec::new(),
        }
    }

    /// The generic parameters of declaration `id` at the instance `ty`.
    fn instance(&self, id: DefId, ty: &Type) -> Vec<(TypeParamId, Type)> {
        match ty {
            Type::Named(_, _, args) => self.types[id.0 as usize].instance(args),
            _ => Vec::new(),
        }
    }

    pub fn variant_name(&self, id: DefId, i: usize) -> Option<&str> {
        match &self.types[id.0 as usize].kind {
            TypeKind::Enum(e) => Some(e.variants[i].name.as_str()),
            _ => None,
        }
    }
}

/// Expand an or-pattern in the first column into one row per alternative.
fn expand(rows: &[Row]) -> Vec<Row> {
    let mut out = Vec::new();
    let mut work: Vec<Row> = rows.iter().rev().cloned().collect();
    while let Some(row) = work.pop() {
        match row.first() {
            Some(P::Or(alts)) => {
                for alt in alts.iter().rev() {
                    let mut r = vec![alt.clone()];
                    r.extend_from_slice(&row[1..]);
                    work.push(r);
                }
            }
            _ => out.push(row),
        }
    }
    out
}

fn wilds(n: usize) -> Vec<P> {
    vec![P::Wild; n]
}

/// The rows that can match a value built with `ctor`, with its sub-patterns
/// replacing the first column.
fn specialize(rows: &[Row], ctor: &Ctor, arity: usize) -> Vec<Row> {
    rows.iter()
        .filter_map(|row| match &row[0] {
            P::Ctor(c, subs) if c == ctor => {
                let mut r = subs.clone();
                r.extend_from_slice(&row[1..]);
                Some(r)
            }
            P::Ctor(..) => None,
            P::Wild => {
                let mut r = wilds(arity);
                r.extend_from_slice(&row[1..]);
                Some(r)
            }
            P::Or(_) => unreachable!("or-patterns are expanded first"),
        })
        .collect()
}

/// The rows whose first column matches anything, without that column.
fn default_rows(rows: &[Row]) -> Vec<Row> {
    rows.iter()
        .filter(|row| matches!(row[0], P::Wild))
        .map(|row| row[1..].to_vec())
        .collect()
}

fn head_ctors(rows: &[Row]) -> Vec<Ctor> {
    let mut seen: Vec<Ctor> = Vec::new();
    for row in rows {
        if let P::Ctor(c, _) = &row[0] {
            if !seen.contains(c) {
                seen.push(c.clone());
            }
        }
    }
    seen
}

/// Whether `q` matches some value that no row matches. `tys` are the column
/// types.
pub fn useful(env: &Env, rows: &[Row], q: &[P], tys: &[Type]) -> bool {
    if q.is_empty() {
        return rows.is_empty();
    }
    let rows = expand(rows);
    let rest_tys = &tys[1..];
    match &q[0] {
        P::Or(alts) => alts.iter().any(|alt| {
            let mut q2 = vec![alt.clone()];
            q2.extend_from_slice(&q[1..]);
            useful(env, &rows, &q2, tys)
        }),
        P::Ctor(c, subs) => {
            let ftys = env.field_types(c, &tys[0]);
            let spec = specialize(&rows, c, subs.len());
            let mut q2 = subs.clone();
            q2.extend_from_slice(&q[1..]);
            let mut t2 = ftys;
            t2.extend_from_slice(rest_tys);
            useful(env, &spec, &q2, &t2)
        }
        P::Wild => {
            let used = head_ctors(&rows);
            if let Some(all) = env.all_ctors(&tys[0]) {
                if !used.is_empty() && all.iter().all(|c| used.contains(c)) {
                    return all.iter().any(|c| {
                        let ftys = env.field_types(c, &tys[0]);
                        let spec = specialize(&rows, c, ftys.len());
                        let mut q2 = wilds(ftys.len());
                        q2.extend_from_slice(&q[1..]);
                        let mut t2 = ftys;
                        t2.extend_from_slice(rest_tys);
                        useful(env, &spec, &q2, &t2)
                    });
                }
            }
            useful(env, &default_rows(&rows), &q[1..], rest_tys)
        }
    }
}

/// An example of values (one per column in `tys`) that no row matches, or
/// `None` if the rows cover everything.
pub fn missing(env: &Env, rows: &[Row], tys: &[Type]) -> Option<Vec<Ex>> {
    if tys.is_empty() {
        return rows.is_empty().then(Vec::new);
    }
    let rows = expand(rows);
    let rest_tys = &tys[1..];
    let used = head_ctors(&rows);
    let all = env.all_ctors(&tys[0]);
    if let Some(all) = &all {
        if !used.is_empty() && all.iter().all(|c| used.contains(c)) {
            for c in all {
                let ftys = env.field_types(c, &tys[0]);
                let arity = ftys.len();
                let spec = specialize(&rows, c, arity);
                let mut t2 = ftys;
                t2.extend_from_slice(rest_tys);
                if let Some(mut w) = missing(env, &spec, &t2) {
                    let tail = w.split_off(arity);
                    let mut out = vec![Ex::Ctor(c.clone(), w)];
                    out.extend(tail);
                    return Some(out);
                }
            }
            return None;
        }
    }
    let mut w = missing(env, &default_rows(&rows), rest_tys)?;
    let head = match &all {
        Some(all) => match all.iter().find(|c| !used.contains(c)) {
            Some(c) => {
                let n = env.field_types(c, &tys[0]).len();
                Ex::Ctor(c.clone(), vec![Ex::Wild; n])
            }
            None => Ex::Wild,
        },
        None => match &tys[0] {
            Type::Int => {
                let mut n = 0i64;
                while used.contains(&Ctor::Int(n)) {
                    n += 1;
                }
                Ex::Ctor(Ctor::Int(n), Vec::new())
            }
            _ => Ex::Wild,
        },
    };
    w.insert(0, head);
    Some(w)
}

/// An example value as source text, as a pattern would write it.
pub fn show(env: &Env, ex: &Ex, ty: &Type) -> String {
    match ex {
        Ex::Wild => "_".into(),
        Ex::Ctor(c, subs) => {
            let tys = env.field_types(c, ty);
            match c {
                Ctor::None => "None".into(),
                Ctor::Nil => "[]".into(),
                Ctor::Cons => {
                    // `[a, b, *_]`: walk the chain of cells.
                    let mut items = Vec::new();
                    let elem_ty = tys.first().cloned().unwrap_or(Type::Error);
                    let mut cur = ex;
                    let tail_wild = loop {
                        match cur {
                            Ex::Ctor(Ctor::Cons, subs) if subs.len() == 2 => {
                                items.push(show(env, &subs[0], &elem_ty));
                                cur = &subs[1];
                            }
                            Ex::Ctor(Ctor::Nil, _) => break false,
                            _ => break true,
                        }
                    };
                    if tail_wild {
                        items.push("*_".into());
                    }
                    format!("[{}]", items.join(", "))
                }
                Ctor::Tuple(n) => {
                    let parts: Vec<String> = subs
                        .iter()
                        .zip(&tys)
                        .map(|(s, t)| show(env, s, t))
                        .collect();
                    if *n == 1 {
                        format!("({},)", parts.join(", "))
                    } else {
                        format!("({})", parts.join(", "))
                    }
                }
                Ctor::Bool(b) => if *b { "True" } else { "False" }.into(),
                Ctor::Int(n) => n.to_string(),
                Ctor::Str(s) => format!("{s:?}"),
                // There is no `Some(...)` in Ouro: a value is its own
                // pattern.
                Ctor::Some => match subs.first() {
                    Some(Ex::Wild) | None => "_".into(),
                    Some(sub) => show(env, sub, &tys[0]),
                },
                Ctor::Variant(id, i) => {
                    let name = env.variant_name(*id, *i).unwrap_or("?");
                    if subs.is_empty() {
                        name.to_string()
                    } else {
                        let parts: Vec<String> = subs
                            .iter()
                            .zip(&tys)
                            .map(|(s, t)| show(env, s, t))
                            .collect();
                        format!("{name}({})", parts.join(", "))
                    }
                }
                Ctor::Record(id) => {
                    let TypeKind::Record(r) = &env.types[id.0 as usize].kind else {
                        return "_".into();
                    };
                    let name = &env.types[id.0 as usize].name;
                    let parts: Vec<String> = subs
                        .iter()
                        .zip(&r.fields)
                        .zip(&tys)
                        .filter(|((s, _), _)| !matches!(s, Ex::Wild))
                        .map(|((s, f), t)| format!("{}={}", f.name, show(env, s, t)))
                        .collect();
                    if parts.is_empty() {
                        format!("{name}(...)")
                    } else {
                        format!("{name}({})", parts.join(", "))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sema::check::{EnumInfo, FieldInfo, VariantInfo};
    use crate::span::{FileId, Span};

    fn sp() -> Span {
        Span::new(FileId(0), 0, 0)
    }

    /// `enum E: A | B(x: int) | C(l: E | None)`
    fn env() -> Vec<TypeInfo> {
        let field = |name: &str, ty: Type| FieldInfo {
            name: name.into(),
            span: sp(),
            ty,
            default: None,
            private: false,
        };
        let v = |name: &str, fields: Vec<FieldInfo>| VariantInfo {
            name: name.into(),
            span: sp(),
            fields,
            broken: false,
        };
        vec![TypeInfo {
            name: "E".into(),
            span: sp(),
            kind: TypeKind::Enum(EnumInfo {
                variants: vec![
                    v("A", vec![]),
                    v("B", vec![field("x", Type::Int)]),
                    v(
                        "C",
                        vec![field(
                            "l",
                            Type::Optional(Box::new(Type::Named(DefId(0), "E".into(), Vec::new()))),
                        )],
                    ),
                ],
                eq: false,
            }),
            params: Vec::new(),
        }]
    }

    fn e() -> Type {
        Type::Named(DefId(0), "E".into(), Vec::new())
    }

    fn var(i: usize, subs: Vec<P>) -> P {
        P::Ctor(Ctor::Variant(DefId(0), i), subs)
    }

    #[test]
    fn enum_exhaustiveness_and_examples() {
        let types = env();
        let env = Env { types: &types };
        let tys = [e()];
        let rows = vec![vec![var(0, vec![])], vec![var(1, vec![P::Wild])]];
        let w = missing(&env, &rows, &tys).unwrap();
        assert_eq!(show(&env, &w[0], &tys[0]), "C(_)");
        let mut rows = rows;
        rows.push(vec![var(2, vec![P::Wild])]);
        assert!(missing(&env, &rows, &tys).is_none());
    }

    #[test]
    fn nested_optional_examples() {
        let types = env();
        let env = Env { types: &types };
        let tys = [e()];
        // C(None) handled, C(<something>) not.
        let rows = vec![
            vec![var(0, vec![])],
            vec![var(1, vec![P::Wild])],
            vec![var(2, vec![P::Ctor(Ctor::None, vec![])])],
        ];
        let w = missing(&env, &rows, &tys).unwrap();
        assert_eq!(show(&env, &w[0], &tys[0]), "C(_)");
    }

    #[test]
    fn reachability() {
        let types = env();
        let env = Env { types: &types };
        let tys = [e()];
        let rows = vec![vec![var(0, vec![])], vec![P::Wild]];
        // Everything after a wildcard is unreachable.
        assert!(!useful(&env, &rows, &[var(1, vec![P::Wild])], &tys));
        let rows = vec![vec![var(0, vec![])]];
        assert!(useful(&env, &rows, &[var(1, vec![P::Wild])], &tys));
        assert!(!useful(&env, &rows, &[var(0, vec![])], &tys));
        // An or-pattern is useful if any alternative is.
        let q = P::Or(vec![var(0, vec![]), var(1, vec![P::Wild])]);
        assert!(useful(&env, &rows, &[q], &tys));
    }

    #[test]
    fn ints_need_a_wildcard() {
        let types: Vec<TypeInfo> = Vec::new();
        let env = Env { types: &types };
        let tys = [Type::Int];
        let rows = vec![
            vec![P::Ctor(Ctor::Int(0), vec![])],
            vec![P::Ctor(Ctor::Int(1), vec![])],
        ];
        let w = missing(&env, &rows, &tys).unwrap();
        assert_eq!(show(&env, &w[0], &tys[0]), "2");
        let rows = vec![vec![P::Ctor(Ctor::Int(0), vec![])], vec![P::Wild]];
        assert!(missing(&env, &rows, &tys).is_none());
    }

    #[test]
    fn bools_and_optionals() {
        let types: Vec<TypeInfo> = Vec::new();
        let env = Env { types: &types };
        let tys = [Type::Optional(Box::new(Type::Bool))];
        let some = |b| P::Ctor(Ctor::Some, vec![P::Ctor(Ctor::Bool(b), vec![])]);
        let rows = vec![vec![P::Ctor(Ctor::None, vec![])], vec![some(true)]];
        let w = missing(&env, &rows, &tys).unwrap();
        assert_eq!(show(&env, &w[0], &tys[0]), "False");
        let rows = vec![
            vec![P::Ctor(Ctor::None, vec![])],
            vec![some(true)],
            vec![some(false)],
        ];
        assert!(missing(&env, &rows, &tys).is_none());
    }
}
