use crate::driver::span::Span;
use crate::lsp::nav::Found;
use crate::Analysis;

pub(crate) fn describe(a: &Analysis, span: Span) -> Option<Found> {
    let ty = a.typed.rust_refs.get(&span)?;
    Some(Found {
        span,
        hover: Some(format!("Rust type `{ty}`")),
        definition: None,
    })
}
