//! The type representation, the flattening optional constructor, and the
//! one subtyping relation.
//!
//! Reachable today: `str`, `None`, `T | None`, and named types (records and
//! enums, `int`, `float` and `bool` among them). Type aliases are expanded when annotations are lowered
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
    /// The `None` type, whose only value is `None`.
    None,
    /// `T | None`. Never nested and never `Optional(None)`: build it with
    /// [`optional`].
    Optional(Box<Type>),
    List(Box<Type>),
    /// `dict[K, V]`: an insertion-ordered map whose keys are `Eq`.
    Dict(Box<Type>, Box<Type>),
    Tuple(Vec<Type>),
    /// `A | B`: two or more distinct members (records and enums, and at most
    /// one other type), sorted by declaration, never `None` or optional.
    /// Build it with [`union_of`].
    Union(Vec<Type>),
    /// A record or enum, with its name for messages and its type arguments
    /// (empty unless the declaration is generic). Two named types are the
    /// same only if their [`DefId`]s are: records, including those that wrap
    /// one value, are nominal.
    Named(DefId, Arc<str>, Vec<Type>),
    /// A generic parameter, with its name for messages.
    Param(TypeParamId, Arc<str>),
    /// `type[T]`: a type passed as an argument; only a parameter has it, and
    /// nothing of it exists at runtime.
    TypeOf(Box<Type>),
    /// `rust.Name[T, ...]`: an opaque Rust type from the runtime crate.
    Rust(Arc<str>, Vec<Type>),
    /// `fn(A, B) -> R raises E`. `raises` is kept sorted and deduplicated
    /// (build it with [`Type::func`]); `None` never appears in it.
    /// `Type::Error` in `raises` means "not known yet" (an inference hole).
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
        raises: Vec<Type>,
        /// `-> R lends`: the function lends its result to a `with` block.
        lends: bool,
        /// Parameter names and which have defaults; empty for a lambda.
        keys: std::sync::Arc<Keys>,
    },
    /// Unknown, because of an error that has already been reported (a syntax
    /// error node, an unknown name, ...). It is compatible with everything,
    /// so no further diagnostics follow from it.
    Error,
}

/// The error types a `raises` entry stands for: an error parameter bound to
/// several raised types is their union.
fn raise_members(t: Type) -> Vec<Type> {
    match t {
        Type::Union(ms) => ms,
        t => vec![t],
    }
}

/// The error set `raises` gives after substituting `map`: `None` (raises
/// nothing) drops out and duplicates collapse.
pub fn subst_raises(raises: &[Type], map: &[(TypeParamId, Type)]) -> Vec<Type> {
    let mut out: Vec<Type> = Vec::new();
    for t in raises {
        for s in raise_members(t.subst(map)) {
            if matches!(s, Type::None | Type::Error) || out.contains(&s) {
                continue;
            }
            out.push(s);
        }
    }
    out
}

/// `A | B`: the members flattened, deduplicated and sorted by declaration, so
/// equal sets compare equal. One member is that type itself, and `None`
/// members and optional members lift out: `T | None` is `optional(T)`, so a
/// union never holds `None`.
pub fn union_of(members: Vec<Type>) -> Type {
    let mut out: Vec<Type> = Vec::new();
    let mut has_none = false;
    let mut work: Vec<Type> = members.into_iter().rev().collect();
    while let Some(m) = work.pop() {
        match m {
            Type::Union(inner) => work.extend(inner.into_iter().rev()),
            Type::Optional(inner) => {
                has_none = true;
                work.push(*inner);
            }
            Type::None => has_none = true,
            t if !out.contains(&t) => out.push(t),
            _ => {}
        }
    }
    out.sort_by_key(|t| (t.declared_id(), t.to_string()));
    let value = match out.len() {
        0 => {
            return if has_none {
                Type::None
            } else {
                Type::Union(out)
            }
        }
        1 => out.remove(0),
        _ => Type::Union(out),
    };
    if has_none {
        optional(value)
    } else {
        value
    }
}

/// Whether substituting `map` into the union members `ts` (with `| None` when
/// `with_none`) leaves some value type twice: the members could no longer be
/// told apart.
fn union_repeats(ts: &[Type], with_none: bool, map: &[(TypeParamId, Type)]) -> bool {
    fn cases(t: Type, out: &mut Vec<Type>) {
        match t {
            Type::Union(ms) => ms.into_iter().for_each(|m| cases(m, out)),
            Type::Optional(i) => {
                out.push(Type::None);
                cases(*i, out);
            }
            t => out.push(t),
        }
    }
    let mut seen: Vec<Type> = Vec::new();
    if with_none {
        seen.push(Type::None);
    }
    for t in ts {
        let mut cs = Vec::new();
        cases(t.subst(map), &mut cs);
        for c in cs {
            if seen.contains(&c) {
                return true;
            }
            seen.push(c);
        }
    }
    false
}

/// `t | None`, flattened: `optional(T | None)` is `T | None` and
/// `optional(None)` is `None`.
pub fn optional(t: Type) -> Type {
    match t {
        Type::Optional(_) | Type::None | Type::Error => t,
        t => Type::Optional(Box::new(t)),
    }
}

/// What a function type says about one parameter.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub name: Option<String>,
    pub default: bool,
}

/// The parameter names of a function type. Only the defaults take part in
/// equality: a lambda fits `fn(x: int) -> int`, but a value that takes the
/// default as an `Option` doesn't fit one that doesn't.
#[derive(Clone, Debug, Default)]
pub struct Keys(pub Vec<Key>);

impl Keys {
    pub fn default_at(&self, i: usize) -> bool {
        self.0.get(i).is_some_and(|k| k.default)
    }

    pub fn name_at(&self, i: usize) -> Option<&str> {
        self.0.get(i).and_then(|k| k.name.as_deref())
    }
}

impl PartialEq for Keys {
    fn eq(&self, other: &Keys) -> bool {
        (0..self.0.len().max(other.0.len())).all(|i| self.default_at(i) == other.default_at(i))
    }
}

impl Eq for Keys {}

impl std::hash::Hash for Keys {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (0..self.0.len())
            .map(|i| self.default_at(i))
            .collect::<Vec<_>>()
            .hash(state);
    }
}

impl Type {
    /// A function type: `None` drops out of `raises`, duplicates collapse
    /// and the set is sorted, so equal sets compare equal. An `Error` (a hole)
    /// stays.
    pub fn func(params: Vec<Type>, ret: Type, raises: Vec<Type>) -> Type {
        let mut r: Vec<Type> = Vec::new();
        for t in raises.into_iter().flat_map(raise_members) {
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
            lends: false,
            keys: Default::default(),
        }
    }

    /// The same function type with these parameter keys.
    pub fn with_keys(self, keys: std::sync::Arc<Keys>) -> Type {
        match self {
            Type::Fn {
                params,
                ret,
                raises,
                lends,
                ..
            } => Type::Fn {
                params,
                ret,
                raises,
                lends,
                keys,
            },
            t => t,
        }
    }

    /// The same function type, marked as lending (or not).
    pub fn with_lends(self, value: bool) -> Type {
        match self {
            Type::Fn {
                params,
                ret,
                raises,
                keys,
                ..
            } => Type::Fn {
                params,
                ret,
                raises,
                lends: value,
                keys,
            },
            t => t,
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Type::Error)
    }

    /// Whether the type mentions no generic parameter.
    pub fn is_closed(&self) -> bool {
        match self {
            Type::Param(..) => false,
            Type::Optional(t) | Type::List(t) | Type::TypeOf(t) => t.is_closed(),
            Type::Dict(k, v) => k.is_closed() && v.is_closed(),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().all(Type::is_closed),
            Type::Named(_, _, args) | Type::Rust(_, args) => args.iter().all(Type::is_closed),
            Type::Fn {
                params,
                ret,
                raises,
                ..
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
            Type::Dict(k, v) => k.depth().max(v.depth()),
            Type::Tuple(ts) | Type::Union(ts) | Type::Named(_, _, ts) | Type::Rust(_, ts) => {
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
    /// The declaration that orders `self` in a union: none for the
    /// language's own types (`int` and the other lowercase names), which
    /// come first.
    fn declared_id(&self) -> Option<DefId> {
        match self {
            Type::Named(_, n, _) if n.starts_with(|c: char| c.is_lowercase()) => None,
            t => t.def_id(),
        }
    }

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

    /// Whether `==` is defined (the type is `Eq`). `named` says whether a named type is `Eq` (records opt in with
    /// `implements Eq`; a record that wraps a value is `Eq` when its base
    /// is).
    pub fn is_eq(
        &self,
        named: &dyn Fn(DefId) -> bool,
        param: &dyn Fn(TypeParamId) -> bool,
    ) -> bool {
        match self {
            Type::None | Type::Error => true,
            Type::Rust(n, _) => crate::constructs::rust::is_eq(n),
            Type::Fn { .. } | Type::TypeOf(_) => false,
            Type::Optional(t) | Type::List(t) => t.is_eq(named, param),
            Type::Dict(k, v) => k.is_eq(named, param) && v.is_eq(named, param),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().all(|t| t.is_eq(named, param)),
            // Conditional `Eq`: `Page[T]` is `Eq` when `T` is.
            Type::Named(id, _, args) => named(*id) && args.iter().all(|a| a.is_eq(named, param)),
            // A generic parameter needs an `Eq` bound.
            Type::Param(id, _) => param(*id),
        }
    }

    /// Whether the type is `Ord` by its own shape: the Rust types that order and generic parameters
    /// `param` accepts. Named types and tuples are `Typed::is_ord`'s.
    pub fn is_ord(&self, param: &dyn Fn(TypeParamId) -> bool) -> bool {
        match self {
            Type::Error => true,
            Type::Rust(n, _) => crate::constructs::rust::is_ord(n),
            Type::Param(id, _) => param(*id),
            _ => false,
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
            Type::TypeOf(t) => Type::TypeOf(Box::new(t.subst(map))),
            Type::List(t) => Type::List(Box::new(t.subst(map))),
            Type::Dict(k, v) => Type::Dict(Box::new(k.subst(map)), Box::new(v.subst(map))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| t.subst(map)).collect()),
            Type::Union(ts) => union_of(ts.iter().map(|t| t.subst(map)).collect()),
            Type::Named(id, n, args) => {
                Type::Named(*id, n.clone(), args.iter().map(|t| t.subst(map)).collect())
            }
            Type::Rust(n, args) => {
                Type::Rust(n.clone(), args.iter().map(|t| t.subst(map)).collect())
            }
            Type::Fn {
                params,
                ret,
                raises,
                lends,
                keys,
            } => Type::func(
                params.iter().map(|t| t.subst(map)).collect(),
                ret.subst(map),
                raises.iter().map(|t| t.subst(map)).collect(),
            )
            .with_lends(*lends)
            .with_keys(keys.clone()),
            _ => self.clone(),
        }
    }

    /// `with` wherever the declaration `id` (a contract's `Self`) appears.
    pub fn replace_named(&self, id: DefId, with: &Type) -> Type {
        let go = |t: &Type| t.replace_named(id, with);
        match self {
            Type::Named(d, ..) if *d == id => with.clone(),
            Type::Optional(t) => optional(go(t)),
            Type::List(t) => Type::List(Box::new(go(t))),
            Type::Dict(k, v) => Type::Dict(Box::new(go(k)), Box::new(go(v))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(go).collect()),
            Type::Union(ts) => union_of(ts.iter().map(go).collect()),
            Type::Named(d, n, args) => Type::Named(*d, n.clone(), args.iter().map(go).collect()),
            Type::Rust(n, args) => Type::Rust(n.clone(), args.iter().map(go).collect()),
            Type::Fn {
                params,
                ret,
                raises,
                lends,
                keys,
            } => Type::func(
                params.iter().map(go).collect(),
                go(ret),
                raises.iter().map(go).collect(),
            )
            .with_lends(*lends)
            .with_keys(keys.clone()),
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
                if let Type::Union(ts) = &**inner {
                    if union_repeats(ts, true, map) {
                        return true;
                    }
                }
                inner.collapses_at(map, in_arg)
            }
            Type::List(t) => t.collapses_at(map, in_arg),
            Type::Dict(k, v) => k.collapses_at(map, in_arg) || v.collapses_at(map, in_arg),
            Type::Union(ts) => {
                union_repeats(ts, false, map)
                    || (in_arg
                        && Type::Union(ts.iter().map(|t| t.subst(map)).collect())
                            != self.subst(map))
                    || ts.iter().any(|t| t.collapses_at(map, in_arg))
            }
            Type::Tuple(ts) => ts.iter().any(|t| t.collapses_at(map, in_arg)),
            Type::Named(_, _, args) | Type::Rust(_, args) => {
                args.iter().any(|t| t.collapses_at(map, true))
            }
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
            Type::Optional(t) | Type::List(t) | Type::TypeOf(t) => t.mentions(p),
            Type::Dict(k, v) => k.mentions(p) || v.mentions(p),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(|t| t.mentions(p)),
            Type::Named(_, _, args) | Type::Rust(_, args) => args.iter().any(|t| t.mentions(p)),
            Type::Fn {
                params,
                ret,
                raises,
                ..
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
            Type::Dict(k, v) => k.has_error() || v.has_error(),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(Type::has_error),
            Type::Named(_, _, args) | Type::Rust(_, args) => args.iter().any(Type::has_error),
            Type::Fn {
                params,
                ret,
                raises,
                ..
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
            Type::Optional(t) | Type::List(t) | Type::TypeOf(t) => t.has_params(),
            Type::Dict(k, v) => k.has_params() || v.has_params(),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(Type::has_params),
            Type::Named(_, _, args) | Type::Rust(_, args) => args.iter().any(Type::has_params),
            Type::Fn {
                params,
                ret,
                raises,
                ..
            } => params
                .iter()
                .chain([&**ret])
                .chain(raises)
                .any(Type::has_params),
            _ => false,
        }
    }

    /// Whether `print` and f-strings accept a value of this type: `named`
    /// says which named types can be printed, `param` which generic
    /// parameters (those declared `T: Ord`).
    pub fn is_printable_with(
        &self,
        named: &dyn Fn(DefId) -> bool,
        param: &dyn Fn(TypeParamId) -> bool,
    ) -> bool {
        match self {
            Type::Param(id, _) => param(*id),
            Type::Error => true,
            Type::Rust(n, _) => crate::constructs::rust::is_printable(n),
            Type::Named(id, _, args) => args.is_empty() && named(*id),
            Type::Optional(t) | Type::List(t) => t.is_printable_with(named, param),
            Type::Dict(k, v) => {
                k.is_printable_with(named, param) && v.is_printable_with(named, param)
            }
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
/// Reflexive; `T <: T | None`; `list`, `Optional` and `tuple` are covariant
/// (`dict` is not).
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
        (Type::Union(a), Type::Union(b)) => a.iter().all(|m| b.contains(m)),
        (s, Type::Union(b)) => b.contains(s),
        // Parameters and result must match exactly (their Rust types
        // differ otherwise); raising less is fine.
        (
            Type::Fn {
                params: pa,
                ret: ra,
                raises: sa,
                lends: la,
                keys: ka,
            },
            Type::Fn {
                params: pb,
                ret: rb,
                raises: sb,
                lends: lb,
                keys: kb,
            },
        ) => {
            la == lb
                && ka == kb
                && pa.len() == pb.len()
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
                lends: la,
                keys: ka,
            },
            Type::Fn {
                params: pb,
                ret: rb,
                raises: sb,
                lends: lb,
                keys: kb,
            },
        ) if la == lb
            && ka == kb
            && pa.len() == pb.len()
            && pa.iter().zip(pb).all(|(a, b)| same(a, b))
            && same(ra, rb) =>
        {
            Some(
                Type::func(
                    pa.clone(),
                    (**ra).clone(),
                    sa.iter().chain(sb).cloned().collect(),
                )
                .with_lends(*la)
                .with_keys(ka.clone()),
            )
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
            Type::None => f.write_str("None"),
            Type::Optional(t) if matches!(**t, Type::Fn { .. }) => write!(f, "({t}) | None"),
            Type::Optional(t) => write!(f, "{t} | None"),
            Type::TypeOf(t) => write!(f, "type[{t}]"),
            Type::Fn {
                params,
                ret,
                raises,
                lends,
                keys,
            } => {
                f.write_str("fn(")?;
                for (i, t) in params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    if let Some(n) = keys.name_at(i).filter(|_| keys.0.iter().any(|k| k.default)) {
                        write!(f, "{n}: ")?;
                    }
                    write!(f, "{t}")?;
                    if keys.default_at(i) {
                        f.write_str(" = ...")?;
                    }
                }
                let shown: Vec<&Type> = raises.iter().filter(|t| !t.is_error()).collect();
                if !shown.is_empty() && matches!(**ret, Type::Fn { .. }) {
                    write!(f, ") -> ({ret})")?;
                } else {
                    write!(f, ") -> {ret}")?;
                }
                if *lends {
                    f.write_str(" lends")?;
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
            Type::Dict(k, v) => write!(f, "dict[{k}, {v}]"),
            Type::Union(ts) => {
                for (i, t) in ts.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "{t}")?;
                }
                Ok(())
            }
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
            Type::Rust(name, args) => {
                write!(f, "rust.{name}")?;
                if !args.is_empty() {
                    let shown: Vec<String> = args.iter().map(Type::to_string).collect();
                    write!(f, "[{}]", shown.join(", "))?;
                }
                Ok(())
            }
            Type::Error => f.write_str("<unknown>"),
        }
    }
}

#[cfg(test)]
mod tests;
