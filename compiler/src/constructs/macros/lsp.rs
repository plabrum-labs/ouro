use crate::driver::span::Span;
use crate::lsp::nav::Found;
use crate::pipeline::sema::resolve::Item;
use crate::Analysis;

pub(crate) fn names(a: &Analysis) -> impl Iterator<Item = Span> + '_ {
    a.typed.res.macro_uses.iter().map(|(s, ..)| *s)
}

/// The word of a macro use: the macro's signature and where it is defined.
pub(crate) fn at(a: &Analysis, span: Span) -> Option<Found> {
    let res = &a.typed.res;
    let (_, m, name) = res.macro_uses.iter().find(|(s, ..)| *s == span)?;
    let Some(Item::Func(f)) = res.scopes.get(*m)?.own.get(name) else {
        return None;
    };
    Some(crate::lsp::nav::func_found(a, *f, span))
}
