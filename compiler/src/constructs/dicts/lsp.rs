//! Hover for the methods of `dict` at a call.

use crate::driver::span::Span;
use crate::lsp::nav::{method_calls, Found};
use crate::pipeline::sema::typed::{CallKind, DictMethod};
use crate::Analysis;

fn dict_method_hover(m: DictMethod) -> &'static str {
    match m {
        DictMethod::Get => "def get(self, k: K) -> V | None\n\nThe value for `k`, or `None` when the key is absent. `d[k]` is the same.",
        DictMethod::Set => "def set(self, k: K, v: V) -> dict[K, V]\n\nA dict with `k` set to `v`: replaced in place if present, else added last.",
        DictMethod::Without => "def without(self, k: K) -> dict[K, V]\n\nA dict without the key `k`.",
        DictMethod::Keys => "def keys(self) -> list[K]\n\nThe keys, in insertion order.",
        DictMethod::Values => "def values(self) -> list[V]\n\nThe values, in insertion order.",
        DictMethod::Items => "def items(self) -> list[tuple[K, V]]\n\nThe key and value pairs, in insertion order.",
    }
}

/// The method-name spans of `dict` method calls.
pub(crate) fn call_names(a: &Analysis) -> Vec<Span> {
    method_calls(&a.module)
        .into_iter()
        .filter(|(_, call)| matches!(a.typed.calls.get(call), Some(CallKind::DictMethod(_))))
        .map(|(name, _)| name)
        .collect()
}

/// Hover for `span`, when it names a `dict` method at a call.
pub(crate) fn call_hover(a: &Analysis, span: Span) -> Option<Found> {
    let (_, call) = method_calls(&a.module)
        .into_iter()
        .find(|(n, _)| *n == span)?;
    let CallKind::DictMethod(m) = a.typed.calls.get(&call)? else {
        return None;
    };
    Some(Found {
        span,
        hover: Some(dict_method_hover(*m).to_string()),
        definition: None,
    })
}
