//! Hover text for built-ins.

use crate::pipeline::sema::resolve::Builtin;

/// Signature lines (Ouro code) and a one-line description for a built-in.
pub fn builtin(b: Builtin) -> (&'static [&'static str], &'static str) {
    match b {
        Builtin::Replace => (
            &["replace(record, field=value, ...) -> record"],
            "A copy of a record with the named fields changed.",
        ),
        Builtin::HostDefinition => (
            &["host_definition(name: Syntax) -> Syntax"],
            "The declaration `name` names, from the compiler. Internal to the `macros` library.",
        ),
        Builtin::HostFresh => (
            &["host_fresh(name: str) -> Syntax"],
            "A new local name built from `name`, unique in the program. Internal to the `macros` library.",
        ),
        Builtin::Collect => (
            &["collect(target: Syntax | None, item) -> None"],
            "Adds `item` to the compile-time list of the value `target` names: its record's `collected()` field. `item` is code, or a `str`, `int` or `bool`, as in a hole.",
        ),
    }
}

/// Hover text for a built-in: its signatures, a blank line, the description.
pub fn builtin_hover(b: Builtin) -> String {
    let (sigs, doc) = builtin(b);
    format!("{}\n\n{doc}", sigs.join("\n"))
}

/// The LSP markdown for hover text: code, then an optional description
/// after a blank line.
pub fn markdown(h: &str) -> String {
    match h.split_once("\n\n") {
        Some((code, doc)) => format!("```ouro\n{code}\n```\n\n{doc}"),
        None => format!("```ouro\n{h}\n```"),
    }
}

#[cfg(test)]
mod tests;
