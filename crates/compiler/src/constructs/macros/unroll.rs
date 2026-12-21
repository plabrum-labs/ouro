//! Contracts for types: a record that implements one gets a copy of each
//! default hook it doesn't write itself, with `Self` made the record.

use std::collections::{HashMap, HashSet};

use ouro_syntax::macros::Node as Wire;
use ouro_syntax::{Kind, Node};

use super::boundary::{Dec, Enc, Expansion, Origin};
use super::derive::{has_method, implemented, push_member, type_name};
use super::expand::{has, name_of, Expander};
use crate::driver::diag::Diagnostic;
use crate::driver::source::ModuleInfo;
use crate::driver::span::Span;

/// Whether a hook takes `self` without a type.
fn hook_takes_self(h: &Node) -> bool {
    let ps = h.part("params");
    !ps.is_absent()
        && ps.parts("items").first().is_some_and(|p| {
            p.kind == Kind::Param && &*p.part("name").text == "self" && p.part("ty").is_absent()
        })
}

fn mentions_self(n: &Node) -> bool {
    (n.kind == Kind::Name && &*n.text == "Self") || n.children.iter().any(mentions_self)
}

/// Whether a hook takes `self`, or has `Self` in a parameter or the result
/// (a static hook like `sum_of(xs: list[Self]) -> Self`).
fn hook_is_for_types(h: &Node) -> bool {
    hook_takes_self(h) || mentions_self(h.part("params")) || mentions_self(h.part("ret"))
}

/// A contract with a hook that takes `self` or mentions `Self` in its
/// signature: records implement it.
pub(crate) fn is_type_contract(d: &Node) -> bool {
    d.kind == Kind::Contract
        && d.part("members")
            .parts("items")
            .iter()
            .any(|m| m.kind.is_decl() && hook_is_for_types(m))
}

pub(crate) fn type_contracts(
    infos: &[ModuleInfo],
    originals: &[Vec<Node>],
) -> HashMap<(usize, String), Node> {
    let mut out = HashMap::new();
    for (m, ds) in originals.iter().enumerate().take(infos.len()) {
        for d in ds.iter().filter(|d| is_type_contract(d)) {
            out.insert((m, name_of(d).to_string()), d.clone());
        }
    }
    out
}

impl Expander<'_> {
    fn type_contract(&self, name: &str) -> Option<Node> {
        let m = self.cur;
        [Some(m), self.imported_from(m, name), self.core]
            .into_iter()
            .flatten()
            .find_map(|t| self.type_contracts.get(&(t, name.to_string())).cloned())
    }

    pub(crate) fn unroll(&mut self, decls: &mut [Node]) {
        for d in decls.iter_mut().filter(|d| is_type_contract(d)) {
            let generic = !d.part("tparams").parts("items").is_empty();
            for h in d.part_mut("members").parts_mut("items") {
                if !h.kind.is_decl() {
                    continue;
                }
                if has(h, "body") && generic {
                    self.diags.push(Diagnostic::error(
                        h.part("name").span,
                        "a contract with type parameters can't have default hooks yet",
                    ));
                }
                *h.part_mut("body") = Node::absent(h.span);
            }
        }
        for d in decls
            .iter_mut()
            .filter(|d| matches!(d.kind, Kind::Record | Kind::Enum))
        {
            for target in implemented(d).to_vec() {
                let Some(name) = type_name(&target) else {
                    continue;
                };
                let Some(contract) = self.type_contract(name) else {
                    continue;
                };
                for hook in contract
                    .part("members")
                    .parts("items")
                    .iter()
                    .filter(|m| m.kind.is_decl())
                {
                    let hook_name = name_of(hook);
                    if has_method(d, hook_name) {
                        continue;
                    }
                    if !has(hook, "body") {
                        if self.derive_failed.contains(name_of(d)) || has(d, "value") {
                            continue;
                        }
                        self.diags.push(
                            Diagnostic::error(
                                target.span,
                                format!(
                                    "`{}` implements `{name}`, so it needs a method `{hook_name}`",
                                    name_of(d)
                                ),
                            )
                            .with_note("the contract has no default for it"),
                        );
                        continue;
                    }
                    if !contract.part("tparams").parts("items").is_empty() {
                        continue;
                    }
                    if let Some(method) = self.copy_hook(hook, d, name, target.span) {
                        push_member(d, method);
                    }
                }
            }
        }
    }

    fn copy_hook(&mut self, hook: &Node, record: &Node, contract: &str, at: Span) -> Option<Node> {
        let mut enc = Enc::user();
        let mut node = enc.wire(hook);
        let Origin::User { spans, .. } = enc.origin else {
            return None;
        };
        let core = hook.span.file == crate::driver::source::CORE_FILE;
        let code = spans.clone();
        let mut spans: Vec<Span> = spans
            .into_iter()
            .map(|s| self.fresh(if core { at } else { s }))
            .collect();
        let tparams: Vec<String> = record
            .part("tparams")
            .parts("items")
            .iter()
            .map(|p| p.part("name").text.to_string())
            .collect();
        let mut cx = Subst {
            record: name_of(record),
            record_span: record.part("name").span,
            tparams: &tparams,
            spans: &mut spans,
            next_mark: &mut self.next_mark,
        };
        cx.node(&mut node);
        for (i, s) in spans.iter().enumerate() {
            let x = Expansion {
                macro_name: contract.to_string(),
                code: Some(code.get(i).copied().unwrap_or(hook.part("name").span)),
                at_use: None,
                op_span: None,
                contract: true,
                blame: None,
            };
            self.expansions.insert(*s, x);
        }
        let mut dec = Dec {
            spans: &spans,
            own: usize::MAX,
            used: HashSet::new(),
            use_span: at,
            next_mark: &mut self.next_mark,
            expansions: &mut self.expansions,
            expansion: Expansion {
                macro_name: contract.to_string(),
                code: None,
                at_use: None,
                op_span: None,
                contract: true,
                blame: None,
            },
            macro_src: None,
            diags: Vec::new(),
        };
        let out = dec.decl(&node);
        let diags = std::mem::take(&mut dec.diags);
        self.diags.extend(diags);
        out
    }
}

struct Subst<'a> {
    record: &'a str,
    record_span: Span,
    tparams: &'a [String],
    spans: &'a mut Vec<Span>,
    next_mark: &'a mut u32,
}

impl Subst<'_> {
    fn node(&mut self, n: &mut Wire) {
        if n.kind == Kind::Name && n.text == "Self" && n.children.is_empty() {
            n.text = self.record.to_string();
            n.at = self.at(self.record_span);
            return;
        }
        if n.kind == Kind::TName && n.children.len() == 1 && n.children[0].text == "Self" {
            // The record's name, so that it resolves where the record is.
            let at = self.at(self.record_span);
            n.at = at;
            n.children =
                std::iter::once(Wire::leaf(Kind::Name, self.record, at))
                    .chain(self.tparams.iter().map(|p| {
                        Wire::new(Kind::TName, "", vec![Wire::leaf(Kind::Name, p, at)], at)
                    }))
                    .collect();
            return;
        }
        for c in &mut n.children {
            self.node(c);
        }
    }

    fn at(&mut self, span: Span) -> i64 {
        *self.next_mark += 1;
        self.spans.push(span.marked(*self.next_mark));
        self.spans.len() as i64 - 1
    }
}
