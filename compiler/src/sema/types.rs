//! The type representation, the flattening optional constructor, and the
//! one subtyping relation.
//!
//! Reachable today: `int`, `float`, `bool`, `str`, `None`, `T | None`, and
//! named types (records and enums). The other variants keep the shape
//! `architecture.md` describes so later stages don't need a new
//! representation. Type aliases are expanded when annotations are lowered
//! and never appear here.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

thread_local! {
    /// Module-qualified names for types whose plain name is shared with a
    /// type in another module, so messages can tell them apart.
    static QUALIFIED: RefCell<HashMap<DefId, Arc<str>>> = RefCell::new(HashMap::new());
}

/// Install the qualified names used when displaying types (replacing any
/// earlier set on this thread).
pub fn set_qualified_names(names: HashMap<DefId, Arc<str>>) {
    QUALIFIED.with(|q| *q.borrow_mut() = names);
}

/// A type declaration (record, enum, alias, contract, ...):
/// an index into the resolver's type table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DefId(pub u32);

/// A generic parameter of a function or type declaration; ids are unique
/// across the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TypeParamId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    /// A calendar date.
    Date,
    /// The `None` type, whose only value is `None`.
    None,
    /// `T | None`. Never nested and never `Optional(None)`: build it with
    /// [`optional`].
    Optional(Box<Type>),
    List(Box<Type>),
    Tuple(Vec<Type>),
    /// A record or enum, with its name for messages and its type arguments
    /// (empty unless the declaration is generic). Two named types are the
    /// same only if their [`DefId`]s are: records, including those that wrap
    /// one value, are nominal.
    Named(DefId, Arc<str>, Vec<Type>),
    /// A generic parameter, with its name for messages.
    Param(TypeParamId, Arc<str>),
    /// `fn(A, B) -> R raises E`. `raises` is kept sorted and deduplicated
    /// (build it with [`Type::func`]); `None` never appears in it.
    /// `Type::Error` in `raises` means "not known yet" (an inference hole).
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
        raises: Vec<Type>,
    },
    /// Unknown, because of an error that has already been reported (a syntax
    /// error node, an unknown name, ...). It is compatible with everything,
    /// so no further diagnostics follow from it.
    Error,
}

/// The error set `raises` gives after substituting `map`: `None` (raises
/// nothing) drops out and duplicates collapse.
pub fn subst_raises(raises: &[Type], map: &[(TypeParamId, Type)]) -> Vec<Type> {
    let mut out: Vec<Type> = Vec::new();
    for t in raises {
        let s = t.subst(map);
        if matches!(s, Type::None | Type::Error) || out.contains(&s) {
            continue;
        }
        out.push(s);
    }
    out
}

/// `t | None`, flattened: `optional(T | None)` is `T | None` and
/// `optional(None)` is `None`.
pub fn optional(t: Type) -> Type {
    match t {
        Type::Optional(_) | Type::None | Type::Error => t,
        t => Type::Optional(Box::new(t)),
    }
}

impl Type {
    /// A function type: `None` drops out of `raises`, duplicates collapse
    /// and the set is sorted, so equal sets compare equal. An `Error` (a hole)
    /// stays.
    pub fn func(params: Vec<Type>, ret: Type, raises: Vec<Type>) -> Type {
        let mut r: Vec<Type> = Vec::new();
        for t in raises {
            if matches!(t, Type::None) || r.contains(&t) {
                continue;
            }
            r.push(t);
        }
        r.sort_by_key(|t| (t.def_id(), t.to_string()));
        Type::Fn {
            params,
            ret: Box::new(ret),
            raises: r,
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Type::Error)
    }

    /// Whether the type mentions no generic parameter.
    pub fn is_closed(&self) -> bool {
        match self {
            Type::Param(..) => false,
            Type::Optional(t) | Type::List(t) => t.is_closed(),
            Type::Tuple(ts) => ts.iter().all(Type::is_closed),
            Type::Named(_, _, args) => args.iter().all(Type::is_closed),
            Type::Fn {
                params,
                ret,
                raises,
            } => params
                .iter()
                .chain([&**ret])
                .chain(raises)
                .all(Type::is_closed),
            _ => true,
        }
    }

    /// How deeply type constructors nest: `int` is 1, `list[list[int]]` 3.
    pub fn depth(&self) -> usize {
        1 + match self {
            Type::Optional(t) | Type::List(t) => t.depth(),
            Type::Tuple(ts) | Type::Named(_, _, ts) => {
                ts.iter().map(Type::depth).max().unwrap_or(0)
            }
            Type::Fn { params, ret, .. } => params
                .iter()
                .chain([&**ret])
                .map(Type::depth)
                .max()
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// The declaration of a named type.
    pub fn def_id(&self) -> Option<DefId> {
        match self {
            Type::Named(id, _, _) => Some(*id),
            _ => None,
        }
    }

    pub fn is_optional(&self) -> bool {
        matches!(self, Type::Optional(_))
    }

    /// The `T` of `T | None`, or the type itself.
    pub fn without_none(&self) -> &Type {
        match self {
            Type::Optional(t) => t,
            t => t,
        }
    }

    /// Whether `==` is defined (the type is `Eq`). `float` is not `Eq`.
    /// `named` says whether a named type is `Eq` (records opt in with
    /// `implements Eq`; a record that wraps a value is `Eq` when its base
    /// is).
    pub fn is_eq(
        &self,
        named: &dyn Fn(DefId) -> bool,
        param: &dyn Fn(TypeParamId) -> bool,
    ) -> bool {
        match self {
            Type::Int | Type::Str | Type::Bool | Type::Date | Type::None | Type::Error => true,
            Type::Float | Type::Fn { .. } => false,
            Type::Optional(t) | Type::List(t) => t.is_eq(named, param),
            Type::Tuple(ts) => ts.iter().all(|t| t.is_eq(named, param)),
            // Conditional `Eq`: `Page[T]` is `Eq` when `T` is.
            Type::Named(id, _, args) => named(*id) && args.iter().all(|a| a.is_eq(named, param)),
            // A generic parameter needs an `Eq` bound.
            Type::Param(id, _) => param(*id),
        }
    }

    /// Replace generic parameters by the types `map` gives them. The
    /// optional constructor re-flattens, so `T | None` at `T = int | None`
    /// is `int | None`.
    pub fn subst(&self, map: &[(TypeParamId, Type)]) -> Type {
        if map.is_empty() {
            return self.clone();
        }
        match self {
            Type::Param(id, _) => map
                .iter()
                .find(|(p, _)| p == id)
                .map_or_else(|| self.clone(), |(_, t)| t.clone()),
            Type::Optional(t) => optional(t.subst(map)),
            Type::List(t) => Type::List(Box::new(t.subst(map))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| t.subst(map)).collect()),
            Type::Named(id, n, args) => {
                Type::Named(*id, n.clone(), args.iter().map(|t| t.subst(map)).collect())
            }
            Type::Fn {
                params,
                ret,
                raises,
            } => Type::func(
                params.iter().map(|t| t.subst(map)).collect(),
                ret.subst(map),
                raises.iter().map(|t| t.subst(map)).collect(),
            ),
            _ => self.clone(),
        }
    }

    /// Whether substituting `map` would nest an optional inside an optional
    /// somewhere codegen can't convert. A `T | None` that is a field, a
    /// parameter, a result or a list or tuple element is converted between
    /// the generic and the flattened representation, so it is fine; one
    /// inside the arguments of another generic type (`Q[T | None]`) is not.
    pub fn collapses(&self, map: &[(TypeParamId, Type)]) -> bool {
        self.collapses_at(map, false)
    }

    fn collapses_at(&self, map: &[(TypeParamId, Type)], in_arg: bool) -> bool {
        match self {
            Type::Optional(inner) => {
                if in_arg {
                    if let Type::Param(p, _) = &**inner {
                        if let Some((_, t)) = map.iter().find(|(q, _)| q == p) {
                            if matches!(t, Type::Optional(_) | Type::None) {
                                return true;
                            }
                        }
                    }
                }
                inner.collapses_at(map, in_arg)
            }
            Type::List(t) => t.collapses_at(map, in_arg),
            Type::Tuple(ts) => ts.iter().any(|t| t.collapses_at(map, in_arg)),
            Type::Named(_, _, args) => args.iter().any(|t| t.collapses_at(map, true)),
            Type::Fn { params, ret, .. } => params
                .iter()
                .chain([&**ret])
                .any(|t| t.collapses_at(map, true)),
            _ => false,
        }
    }

    /// Whether the type mentions generic parameter `p`.
    pub fn mentions(&self, p: TypeParamId) -> bool {
        match self {
            Type::Param(id, _) => *id == p,
            Type::Optional(t) | Type::List(t) => t.mentions(p),
            Type::Tuple(ts) => ts.iter().any(|t| t.mentions(p)),
            Type::Named(_, _, args) => args.iter().any(|t| t.mentions(p)),
            Type::Fn {
                params,
                ret,
                raises,
            } => params
                .iter()
                .chain([&**ret])
                .chain(raises)
                .any(|t| t.mentions(p)),
            _ => false,
        }
    }

    /// The name of a named type as messages show it (without type
    /// arguments): module-qualified when another module has a type of the
    /// same name.
    pub fn message_name(&self) -> Option<String> {
        match self {
            Type::Named(id, name, _) => Some(
                QUALIFIED
                    .with(|q| q.borrow().get(id).cloned())
                    .unwrap_or_else(|| name.clone())
                    .to_string(),
            ),
            _ => None,
        }
    }

    /// Whether `Type::Error` (an unknown or not-yet-inferred type) appears
    /// anywhere inside the type, as in `list[<unknown>]`.
    pub fn has_error(&self) -> bool {
        match self {
            Type::Error => true,
            Type::Optional(t) | Type::List(t) => t.has_error(),
            Type::Tuple(ts) => ts.iter().any(Type::has_error),
            Type::Named(_, _, args) => args.iter().any(Type::has_error),
            Type::Fn {
                params,
                ret,
                raises,
            } => params
                .iter()
                .chain([&**ret])
                .chain(raises)
                .any(Type::has_error),
            _ => false,
        }
    }

    /// Whether the type mentions a generic parameter.
    pub fn has_params(&self) -> bool {
        match self {
            Type::Param(..) => true,
            Type::Optional(t) | Type::List(t) => t.has_params(),
            Type::Tuple(ts) => ts.iter().any(Type::has_params),
            Type::Named(_, _, args) => args.iter().any(Type::has_params),
            Type::Fn {
                params,
                ret,
                raises,
            } => params
                .iter()
                .chain([&**ret])
                .chain(raises)
                .any(Type::has_params),
            _ => false,
        }
    }

    /// Whether `print` and f-strings accept a value of this type.
    pub fn is_printable(&self) -> bool {
        match self {
            Type::Int | Type::Float | Type::Bool | Type::Str | Type::Date | Type::Error => true,
            Type::Optional(t) => t.is_printable(),
            _ => false,
        }
    }
}

/// Equality that tolerates `Error`: each is a subtype of the other.
pub fn same(a: &Type, b: &Type) -> bool {
    is_subtype(a, b) && is_subtype(b, a)
}

/// `s <: t`: a value of type `s` may be used where `t` is expected.
///
/// Reflexive; `T <: T | None`; `list`, `Optional` and `tuple` are covariant.
/// [`Type::Error`] is compatible both ways.
pub fn is_subtype(s: &Type, t: &Type) -> bool {
    match (s, t) {
        (Type::Error, _) | (_, Type::Error) => true,
        _ if s == t => true,
        (Type::None, Type::Optional(_)) => true,
        (Type::Optional(a), Type::Optional(b)) => is_subtype(a, b),
        (s, Type::Optional(b)) => is_subtype(s, b),
        (Type::List(a), Type::List(b)) => is_subtype(a, b),
        (Type::Tuple(a), Type::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| is_subtype(a, b))
        }
        // Parameters and result must match exactly (their Rust types
        // differ otherwise); raising less is fine.
        (
            Type::Fn {
                params: pa,
                ret: ra,
                raises: sa,
            },
            Type::Fn {
                params: pb,
                ret: rb,
                raises: sb,
            },
        ) => {
            pa.len() == pb.len()
                && pa.iter().zip(pb).all(|(a, b)| same(a, b))
                && same(ra, rb)
                && (sb.contains(&Type::Error) || sa.iter().all(|e| e.is_error() || sb.contains(e)))
        }
        _ => false,
    }
}

/// The smallest type both `a` and `b` are subtypes of, if there is one:
/// `join(int, None)` is `int | None`, and `join(list[int], list[None])` is
/// `list[int | None]`. Used where two values meet, such as
/// the arms of a conditional expression and the sides of `==`.
pub fn join(a: &Type, b: &Type) -> Option<Type> {
    if a.is_error() || b.is_error() {
        return Some(Type::Error);
    }
    if is_subtype(a, b) {
        return Some(b.clone());
    }
    if is_subtype(b, a) {
        return Some(a.clone());
    }
    match (a, b) {
        (Type::None, t) | (t, Type::None) => Some(optional(t.clone())),
        (Type::Optional(x), y) | (y, Type::Optional(x)) => join(x, y).map(optional),
        (Type::List(x), Type::List(y)) => Some(Type::List(Box::new(join(x, y)?))),
        (
            Type::Fn {
                params: pa,
                ret: ra,
                raises: sa,
            },
            Type::Fn {
                params: pb,
                ret: rb,
                raises: sb,
            },
        ) if pa.len() == pb.len() && pa.iter().zip(pb).all(|(a, b)| same(a, b)) && same(ra, rb) => {
            Some(Type::func(
                pa.clone(),
                (**ra).clone(),
                sa.iter().chain(sb).cloned().collect(),
            ))
        }
        (Type::Tuple(xs), Type::Tuple(ys)) if xs.len() == ys.len() => Some(Type::Tuple(
            xs.iter()
                .zip(ys)
                .map(|(x, y)| join(x, y))
                .collect::<Option<_>>()?,
        )),
        _ => None,
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Int => f.write_str("int"),
            Type::Float => f.write_str("float"),
            Type::Bool => f.write_str("bool"),
            Type::Str => f.write_str("str"),
            Type::Date => f.write_str("Date"),
            Type::None => f.write_str("None"),
            Type::Optional(t) if matches!(**t, Type::Fn { .. }) => write!(f, "({t}) | None"),
            Type::Optional(t) => write!(f, "{t} | None"),
            Type::Fn {
                params,
                ret,
                raises,
            } => {
                f.write_str("fn(")?;
                for (i, t) in params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{t}")?;
                }
                let shown: Vec<&Type> = raises.iter().filter(|t| !t.is_error()).collect();
                if !shown.is_empty() && matches!(**ret, Type::Fn { .. }) {
                    write!(f, ") -> ({ret})")?;
                } else {
                    write!(f, ") -> {ret}")?;
                }
                if !shown.is_empty() {
                    f.write_str(" raises ")?;
                    for (i, t) in shown.iter().enumerate() {
                        if i > 0 {
                            f.write_str(" | ")?;
                        }
                        write!(f, "{t}")?;
                    }
                }
                Ok(())
            }
            Type::List(t) => write!(f, "list[{t}]"),
            Type::Tuple(ts) => {
                f.write_str("tuple[")?;
                for (i, t) in ts.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{t}")?;
                }
                f.write_str("]")
            }
            Type::Named(id, name, args) => {
                match QUALIFIED.with(|q| q.borrow().get(id).cloned()) {
                    Some(q) => f.write_str(&q)?,
                    None => f.write_str(name)?,
                }
                if !args.is_empty() {
                    f.write_str("[")?;
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            f.write_str(", ")?;
                        }
                        write!(f, "{a}")?;
                    }
                    f.write_str("]")?;
                }
                Ok(())
            }
            Type::Param(_, name) => f.write_str(name),
            Type::Error => f.write_str("<unknown>"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(t: Type) -> Type {
        optional(t)
    }

    #[test]
    fn same_named_types_display_with_their_module() {
        let a = Type::Named(DefId(1), "Point".into(), Vec::new());
        let b = Type::Named(DefId(2), "Point".into(), Vec::new());
        set_qualified_names(HashMap::from([
            (DefId(1), "geometry.Point".into()),
            (DefId(2), "shapes.Point".into()),
        ]));
        assert_eq!(a.to_string(), "geometry.Point");
        assert_eq!(opt(b.clone()).to_string(), "shapes.Point | None");
        assert_eq!(b.message_name().as_deref(), Some("shapes.Point"));
        set_qualified_names(HashMap::new());
        assert_eq!(a.to_string(), "Point");
    }

    #[test]
    fn optional_flattens() {
        let int_opt = opt(Type::Int);
        assert_eq!(int_opt, Type::Optional(Box::new(Type::Int)));
        assert_eq!(opt(int_opt.clone()), int_opt);
        assert_eq!(opt(opt(opt(Type::Str))), opt(Type::Str));
        assert_eq!(opt(Type::None), Type::None);
        assert_eq!(opt(Type::Error), Type::Error);
        // A list of optionals is not itself optional.
        let l = Type::List(Box::new(int_opt.clone()));
        assert_eq!(opt(l.clone()), Type::Optional(Box::new(l)));
    }

    #[test]
    fn optional_subtyping() {
        let int_opt = opt(Type::Int);
        assert!(is_subtype(&Type::Int, &Type::Int));
        assert!(is_subtype(&Type::Int, &int_opt));
        assert!(is_subtype(&Type::None, &int_opt));
        assert!(is_subtype(&int_opt, &int_opt));
        assert!(!is_subtype(&int_opt, &Type::Int));
        assert!(!is_subtype(&Type::None, &Type::Int));
        assert!(!is_subtype(&Type::Float, &int_opt));
        assert!(!is_subtype(&Type::Int, &Type::Float));
        // Covariance.
        assert!(is_subtype(
            &Type::List(Box::new(Type::Int)),
            &Type::List(Box::new(int_opt.clone()))
        ));
        assert!(is_subtype(
            &Type::Tuple(vec![Type::Int, Type::None]),
            &Type::Tuple(vec![int_opt.clone(), int_opt.clone()])
        ));
        // Error is compatible both ways.
        assert!(is_subtype(&Type::Error, &Type::Int));
        assert!(is_subtype(&Type::Str, &Type::Error));
    }

    #[test]
    fn join_widens_with_none() {
        let int_opt = opt(Type::Int);
        assert_eq!(join(&Type::Int, &Type::None), Some(int_opt.clone()));
        assert_eq!(join(&Type::None, &Type::Int), Some(int_opt.clone()));
        assert_eq!(join(&Type::Int, &int_opt), Some(int_opt.clone()));
        assert_eq!(join(&int_opt, &Type::None), Some(int_opt.clone()));
        assert_eq!(join(&Type::None, &Type::None), Some(Type::None));
        assert_eq!(join(&Type::Int, &Type::Float), None);
        assert_eq!(join(&Type::Int, &opt(Type::Str)), None);
        let list = |t: Type| Type::List(Box::new(t));
        assert_eq!(
            join(&list(Type::Int), &list(Type::None)),
            Some(list(int_opt.clone()))
        );
        assert_eq!(
            join(&opt(list(Type::Int)), &list(Type::None)),
            Some(opt(list(int_opt.clone())))
        );
        assert_eq!(join(&list(Type::Int), &list(Type::Str)), None);
        assert_eq!(
            join(
                &Type::Tuple(vec![Type::Int, Type::None]),
                &Type::Tuple(vec![Type::None, Type::Str])
            ),
            Some(Type::Tuple(vec![int_opt.clone(), opt(Type::Str)]))
        );
    }

    #[test]
    fn eq_and_printable() {
        let no = |_: DefId| false;
        let np = |_: TypeParamId| false;
        assert!(
            Type::Int.is_eq(&no, &np) && Type::Str.is_eq(&no, &np) && Type::Bool.is_eq(&no, &np)
        );
        assert!(Type::None.is_eq(&no, &np) && opt(Type::Int).is_eq(&no, &np));
        assert!(!Type::Float.is_eq(&no, &np) && !opt(Type::Float).is_eq(&no, &np));
        let rec = Type::Named(DefId(0), "R".into(), Vec::new());
        assert!(!rec.is_eq(&no, &np) && opt(rec.clone()).is_eq(&|_| true, &np));
        assert!(!rec.is_printable());
        assert!(opt(Type::Float).is_printable());
        assert!(!Type::None.is_printable());
        assert!(Type::List(Box::new(Type::Int)).is_eq(&|_| false, &np));
        assert!(!Type::List(Box::new(Type::Float)).is_eq(&|_| false, &np));
        assert!(!Type::Tuple(vec![Type::Int, Type::Float]).is_eq(&|_| false, &np));
        assert!(!Type::List(Box::new(Type::Int)).is_printable());
    }

    #[test]
    fn function_types() {
        let e1 = Type::Named(DefId(1), "E1".into(), Vec::new());
        let e2 = Type::Named(DefId(2), "E2".into(), Vec::new());
        let f = |raises: Vec<Type>| Type::func(vec![Type::Int], Type::Str, raises);
        // Raising less is fine; parameters and results are invariant.
        assert!(is_subtype(&f(vec![]), &f(vec![e1.clone()])));
        assert!(is_subtype(
            &f(vec![e1.clone()]),
            &f(vec![e2.clone(), e1.clone()])
        ));
        assert!(!is_subtype(&f(vec![e1.clone()]), &f(vec![])));
        assert!(!is_subtype(&f(vec![e1.clone()]), &f(vec![e2.clone()])));
        assert!(is_subtype(&f(vec![e1.clone()]), &f(vec![Type::Error])));
        let g = Type::func(vec![Type::Int], opt(Type::Str), vec![]);
        assert!(!is_subtype(&f(vec![]), &g));
        assert!(!is_subtype(&g, &f(vec![])));
        // `None` drops out and order doesn't matter.
        assert_eq!(f(vec![Type::None]), f(vec![]));
        assert_eq!(
            f(vec![e2.clone(), e1.clone()]),
            f(vec![e1.clone(), e2.clone()])
        );
        // Display.
        assert_eq!(f(vec![]).to_string(), "fn(int) -> str");
        assert_eq!(
            f(vec![e2.clone(), e1.clone()]).to_string(),
            "fn(int) -> str raises E1 | E2"
        );
        assert_eq!(opt(f(vec![])).to_string(), "(fn(int) -> str) | None");
        let outer = Type::func(vec![], f(vec![]), vec![e1.clone()]);
        assert_eq!(outer.to_string(), "fn() -> (fn(int) -> str) raises E1");
        assert!(!f(vec![]).is_eq(&|_| true, &|_| true));
        // A function that returns `T | None` collapses at `T = int | None`.
        let tp = Type::Param(TypeParamId(0), "T".into());
        let h = Type::func(vec![tp.clone()], opt(tp.clone()), vec![]);
        assert!(h.collapses(&[(TypeParamId(0), opt(Type::Int))]));
        assert!(!h.collapses(&[(TypeParamId(0), Type::Int)]));
    }

    #[test]
    fn display() {
        assert_eq!(opt(Type::Int).to_string(), "int | None");
        assert_eq!(Type::None.to_string(), "None");
        assert_eq!(
            opt(Type::Named(DefId(3), "InvoiceId".into(), Vec::new())).to_string(),
            "InvoiceId | None"
        );
    }
}
