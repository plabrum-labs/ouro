//! Hover text for built-ins and the fields of `Date`. Keep the one-liners
//! consistent with the built-in reference in `docs/guide.md` (§4).

use crate::pipeline::sema::resolve::Builtin;

/// Signature lines (Ouro code) and a one-line description for a built-in.
pub fn builtin(b: Builtin) -> (&'static [&'static str], &'static str) {
    match b {
        Builtin::Print => (
            &["print(x, ...) -> None"],
            "Prints its arguments separated by one space, then a newline.",
        ),
        Builtin::Int => (
            &["int(x: float) -> int"],
            "Truncates toward zero. It doesn't parse text: use `parse_int`.",
        ),
        Builtin::Float => (
            &["float(x: int) -> float"],
            "Converts an `int` to a `float`.",
        ),
        Builtin::Str => (
            &["str(x) -> str"],
            "Text of an `int`, `float`, `bool`, `str` or an optional of one of those.",
        ),
        Builtin::Bool => (
            &["bool"],
            "A type name only; to test a number write `n != 0`.",
        ),
        Builtin::CheckedAdd => (
            &["checked_add(a: int, b: int) -> int | None"],
            "`a + b`, or `None` if it would overflow.",
        ),
        Builtin::CheckedSub => (
            &["checked_sub(a: int, b: int) -> int | None"],
            "`a - b`, or `None` on overflow.",
        ),
        Builtin::CheckedMul => (
            &["checked_mul(a: int, b: int) -> int | None"],
            "`a * b`, or `None` on overflow.",
        ),
        Builtin::CheckedDiv => (
            &["checked_div(a: int, b: int) -> int | None"],
            "`a // b`, or `None` if `b` is `0` or the result overflows.",
        ),
        Builtin::CheckedMod => (
            &["checked_mod(a: int, b: int) -> int | None"],
            "`a % b` with floor semantics, or `None` if `b` is `0`.",
        ),
        Builtin::CheckedPow => (
            &["checked_pow(base: int, exp: int) -> int | None"],
            "`base ** exp`, or `None` if `exp < 0` or the result overflows.",
        ),
        Builtin::Replace => (
            &["replace(record, field=value, ...) -> record"],
            "A copy of a record with the named fields changed.",
        ),
        Builtin::Len => (
            &["len(s: str) -> int", "len(xs: list[T]) -> int"],
            "The number of code points or elements.",
        ),
        Builtin::Sum => (
            &["sum(xs: list[int]) -> int", "sum(xs: list[float]) -> float"],
            "The sum of a list; the empty list gives `0` or `0.0`.",
        ),
        Builtin::Max => (
            &["max(xs: list[T]) -> T | None", "max(a: T, b: T) -> T"],
            "The largest of a list (`None` if empty) or of two values of one type.",
        ),
        Builtin::Min => (
            &["min(xs: list[T]) -> T | None", "min(a: T, b: T) -> T"],
            "The smallest of a list (`None` if empty) or of two values of one type.",
        ),
        Builtin::Range => (
            &[
                "range(stop: int) -> list[int]",
                "range(start: int, stop: int) -> list[int]",
            ],
            "The integers from `start` (default 0) up to but not including `stop`.",
        ),
        Builtin::Date => (
            &["Date.of(year: int, month: int, day: int) -> Date | None"],
            "A calendar date; `None` when the date doesn't exist.",
        ),
        Builtin::DateTime => (
            &["DateTime.of(year: int, month: int, day: int, hour: int, minute: int, second: int, offset_minutes: int) -> DateTime | None"],
            "A calendar date and time of day with a UTC offset; `None` when it doesn't exist.",
        ),
        Builtin::Join => (
            &["join(parts: list[str], sep: str) -> str"],
            "Concatenates `parts` with `sep` between them.",
        ),
        Builtin::Chars => (
            &["chars(s: str) -> list[str]"],
            "One string per code point.",
        ),
        Builtin::Split => (
            &["split(s: str, sep: str) -> list[str]"],
            "Splits at every occurrence of `sep`.",
        ),
        Builtin::ParseInt => (
            &["parse_int(s: str) -> int | None"],
            "An optional sign and ASCII digits; anything else gives `None`.",
        ),
        Builtin::Exp => (
            &["exp(x: float) -> float"],
            "`e ** x`, from the `math` module (`from math import exp`). `exp(1000.0)` is `inf`.",
        ),
        Builtin::Log => (
            &["log(x: float) -> float"],
            "The natural logarithm, from the `math` module (`from math import log`). `log(0.0)` is `-inf`, `log(-1.0)` is `nan`.",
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
        Builtin::Strip => (
            &["strip(s: str) -> str"],
            "Removes leading and trailing whitespace.",
        ),
        Builtin::RustCall => (
            &["rust_call(path: str, ...) -> T"],
            "Calls the runtime function `ouro_rt::<path>`. Shipped library modules only.",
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
