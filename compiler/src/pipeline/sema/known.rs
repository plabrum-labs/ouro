//! The names in `core` the compiler relies on. It knows what each one is for
//! (a `for` goes through an `Iterable`, `<` calls `Lt`), not how it works:
//! that is Ouro in `core.ouro`.

use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::{Item, Resolution};
use crate::pipeline::sema::types::{DefId, Type};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    Outcome,
    Field,
    Iterable,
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
            Known::Outcome => ("Outcome", ""),
            Known::Field => ("Field", ""),
            Known::Iterable => ("Iterable", "items"),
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
