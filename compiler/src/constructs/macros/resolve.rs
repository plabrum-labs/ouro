use crate::driver::source::CORE_FILE;
use crate::driver::span::Span;
use crate::pipeline::sema::resolve::{LocalId, Resolution};

/// The module a name means what it means in, when a macro wrote it there
/// (a `quote:`'s free names) or moved it from there (a collected item):
/// the module of the file it was written in.
pub(crate) fn home_module(res: &Resolution, span: Span, cur: usize) -> Option<usize> {
    // A copied core hook stands at the record, but was written in
    // `core`.
    let core_copy = res
        .expansions
        .get(&span)
        .and_then(|x| x.code)
        .is_some_and(|c| c.file == CORE_FILE && span.file != CORE_FILE);
    let file = if core_copy { CORE_FILE } else { span.file };
    let m = res.modules.iter().position(|m| m.file == file)?;
    (m != cur).then_some(m)
}

/// Whether a name written in another module sees `local`: only if the same
/// code bound it, as a quote's own parameters and locals are.
pub(crate) fn sees_local(res: &Resolution, local: LocalId, span: Span) -> bool {
    res.local(local).span.file == span.file
}
