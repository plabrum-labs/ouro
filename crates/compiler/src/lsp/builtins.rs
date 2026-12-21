//! Hover text for built-ins and the fields of `Date`.

use crate::pipeline::sema::resolve::Builtin;

/// Signature lines (Ouro code) and a one-line description for a built-in.
pub fn builtin(b: Builtin) -> (&'static [&'static str], &'static str) {
    match b {
        Builtin::Replace => (
            &["replace(record, field=value, ...) -> record"],
            "A copy of a record with the named fields changed.",
        ),
        Builtin::Date => (
            &["Date.of(year: int, month: int, day: int) -> Date | None"],
            "A calendar date; `None` when the date doesn't exist.",
        ),
        Builtin::DateTime => (
            &["DateTime.of(year: int, month: int, day: int, hour: int, minute: int, second: int, offset_minutes: int) -> DateTime | None"],
            "A calendar date and time of day with a UTC offset; `None` when it doesn't exist.",
        ),
        Builtin::FullMatch => (
            &["full_match(s: str, pattern: str) -> bool"],
            "Whether the whole of `s` matches the regular expression `pattern`. Internal to the library.",
        ),
        Builtin::HostDefinition => (
            &["host_definition(name: Syntax) -> Syntax"],
            "The declaration `name` names, from the compiler. Internal to the `macros` library.",
        ),
        Builtin::Collect => (
            &["collect(target: Syntax | None, item) -> None"],
            "Adds `item` to the compile-time list of the value `target` names: its record's `collected()` field. `item` is code, or a `str`, `int` or `bool`, as in a hole.",
        ),
        Builtin::Now => (
            &["now() -> DateTime"],
            "The current time in UTC.",
        ),
    }
}

/// Hover text for a built-in: its signatures, a blank line, the description.
pub fn builtin_hover(b: Builtin) -> String {
    let (sigs, doc) = builtin(b);
    format!("{}\n\n{doc}", sigs.join("\n"))
}

/// Hover text for a field of `Date`.
pub fn date_field_hover(name: &str) -> Option<String> {
    let doc = match name {
        "year" => "The year.",
        "month" => "The month, 1 to 12.",
        "day" => "The day of the month, starting at 1.",
        "weekday" => "Monday = 0 … Sunday = 6.",
        _ => return None,
    };
    Some(format!("{name}: int\n\n{doc}"))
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
