//! Hover for the methods of `str` at a call.

use crate::driver::span::Span;
use crate::lsp::nav::{method_calls, Found};
use crate::pipeline::sema::typed::{CallKind, StrMethod};
use crate::Analysis;

/// Signature and description of a `str` method.
fn str_method_hover(m: StrMethod) -> &'static str {
    match m {
        StrMethod::Contains => {
            "def contains(self, sub: str) -> bool\n\nWhether `sub` occurs anywhere in the string."
        }
        StrMethod::StartsWith => {
            "def startswith(self, prefix: str) -> bool\n\nWhether the string begins with `prefix`."
        }
        StrMethod::EndsWith => {
            "def endswith(self, suffix: str) -> bool\n\nWhether the string ends with `suffix`."
        }
        StrMethod::Lower => "def lower(self) -> str\n\nThe string with every letter in lower case.",
        StrMethod::Upper => "def upper(self) -> str\n\nThe string with every letter in upper case.",
        StrMethod::Strip => "def strip(self) -> str\n\nThe string without white space at either end.",
        StrMethod::Chars => "def chars(self) -> list[str]\n\nThe string's characters, one string each.",
        StrMethod::Split => "def split(self, sep: str) -> list[str]\n\nThe pieces between occurrences of `sep`; an empty `sep` gives the characters.",
        StrMethod::Join => "def join(self, parts: list[str]) -> str\n\nThe parts with this string between them: `\", \".join(xs)`.",
        StrMethod::Replace => "def replace(self, old: str, new: str) -> str\n\nThe string with every occurrence of `old` replaced by `new`.",
        StrMethod::RemovePrefix => "def removeprefix(self, prefix: str) -> str\n\nThe string without `prefix` at the start, if it has it.",
        StrMethod::RemoveSuffix => "def removesuffix(self, suffix: str) -> str\n\nThe string without `suffix` at the end, if it has it.",
        StrMethod::Find => "def find(self, x: str) -> int | None\n\nThe index of the first occurrence of `x`, or `None` when there is none.",
    }
}

/// The method-name spans of `str` method calls.
pub(crate) fn call_names(a: &Analysis) -> Vec<Span> {
    method_calls(&a.module)
        .into_iter()
        .filter(|(_, call)| matches!(a.typed.calls.get(call), Some(CallKind::StrMethod(_))))
        .map(|(name, _)| name)
        .collect()
}

/// Hover for `span`, when it names a `str` method at a call.
pub(crate) fn call_hover(a: &Analysis, span: Span) -> Option<Found> {
    let (_, call) = method_calls(&a.module)
        .into_iter()
        .find(|(n, _)| *n == span)?;
    let CallKind::StrMethod(m) = a.typed.calls.get(&call)? else {
        return None;
    };
    Some(Found {
        span,
        hover: Some(str_method_hover(*m).to_string()),
        definition: None,
    })
}
