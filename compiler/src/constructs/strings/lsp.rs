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
