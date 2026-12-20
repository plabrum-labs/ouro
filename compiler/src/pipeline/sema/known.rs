//! The names in `core` the compiler relies on. It knows what each one is for
//! (a `for` goes through an `Iterable`, `<` calls `Lt`), not how it works:
//! that is Ouro in `core.ouro`.

use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::{Item, Resolution};
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::sema::Typed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    Bool,
    Int,
    Float,
    Outcome,
    Field,
    Iterable,
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    Neg,
    ToInt,
    ToFloat,
    Equals,
    NotEquals,
    Lt,
    Le,
    Gt,
    Ge,
    BitAnd,
    BitOr,
    Invert,
}

impl Known {
    /// Its name in `core`, and for a contract the hook the compiler calls.
    pub(crate) fn names(self) -> (&'static str, &'static str) {
        match self {
            Known::Bool => ("bool", ""),
            Known::Int => ("int", ""),
            Known::Float => ("float", ""),
            Known::Outcome => ("Outcome", ""),
            Known::Field => ("Field", ""),
            Known::Iterable => ("Iterable", "items"),
            Known::Add => ("Add", "add"),
            Known::Sub => ("Sub", "sub"),
            Known::Mul => ("Mul", "mul"),
            Known::Div => ("Div", "div"),
            Known::FloorDiv => ("FloorDiv", "floor_div"),
            Known::Mod => ("Mod", "mod"),
            Known::Pow => ("Pow", "pow"),
            Known::Neg => ("Neg", "neg"),
            Known::ToInt => ("ToInt", "to_int"),
            Known::ToFloat => ("ToFloat", "to_float"),
            Known::Equals => ("Equals", "equals"),
            Known::NotEquals => ("NotEquals", "not_equals"),
            Known::Lt => ("Lt", "lt"),
            Known::Le => ("Le", "le"),
            Known::Gt => ("Gt", "gt"),
            Known::Ge => ("Ge", "ge"),
            Known::BitAnd => ("BitAnd", "bit_and"),
            Known::BitOr => ("BitOr", "bit_or"),
            Known::Invert => ("Invert", "invert"),
        }
    }

    pub(crate) fn hook(self) -> &'static str {
        self.names().1
    }

    /// The contract `T(x)` goes through for the value type `T`: `int(x)`
    /// is `x.to_int()`.
    pub(crate) fn conversion(self) -> Option<Known> {
        match self {
            Known::Int => Some(Known::ToInt),
            Known::Float => Some(Known::ToFloat),
            _ => None,
        }
    }
}

impl Resolution {
    /// The declaration `core` gives the known name `k`.
    pub(crate) fn known(&self, k: Known) -> Option<DefId> {
        match self.scopes.get(self.core()?)?.own.get(k.names().0)? {
            Item::Type(id) => Some(*id),
            _ => None,
        }
    }
}

impl Checker<'_> {
    /// The `core` contract `k` and its type arguments, if `t` implements it.
    pub(crate) fn known_impl(&self, k: Known, t: &Type) -> Option<(DefId, Vec<Type>)> {
        let c = self.typed.res.known(k)?;
        Some((c, self.impl_args(t, c)?))
    }
}

impl Typed {
    /// The type `core` declares as the known name `k`, as in `int` for a
    /// literal `1`.
    pub(crate) fn known_type(&self, k: Known) -> Type {
        match self.res.known(k) {
            Some(id) => Type::Named(id, k.names().0.into(), Vec::new()),
            None => Type::Error,
        }
    }

    /// Whether `t` is the type `core` declares as `k`.
    pub(crate) fn is_known(&self, t: &Type, k: Known) -> bool {
        matches!(t, Type::Named(id, ..) if self.res.known(k) == Some(*id))
    }

    pub(crate) fn int(&self) -> Type {
        self.known_type(Known::Int)
    }

    pub(crate) fn float(&self) -> Type {
        self.known_type(Known::Float)
    }

    pub(crate) fn bool(&self) -> Type {
        self.known_type(Known::Bool)
    }

    pub(crate) fn is_int(&self, t: &Type) -> bool {
        self.is_known(t, Known::Int)
    }

    pub(crate) fn is_float(&self, t: &Type) -> bool {
        self.is_known(t, Known::Float)
    }

    pub(crate) fn is_bool(&self, t: &Type) -> bool {
        self.is_known(t, Known::Bool)
    }
}
