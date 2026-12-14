//! Contracts for types: a record that implements one gets a copy of each
//! default hook it doesn't write itself, with `Self` made the record.

use ouro_rt::syntax::Kind;
use std::collections::{HashMap, HashSet};

use ouro_rt::macros::Node;

use super::decode::{Dec, Expansion};
use super::encode::{Enc, Origin};
use super::expand::Expander;
use crate::driver::diag::Diagnostic;
use crate::driver::source::ModuleInfo;
use crate::driver::span::Span;
use crate::pipeline::ast::*;

pub fn takes_self(h: &Decl) -> bool {
    h.params
        .as_ref()
        .and_then(|ps| ps.first())
        .is_some_and(|p| p.name.name == "self" && p.ty.is_none())
}

/// A contract with a hook that takes `self`: records implement it.
pub fn is_type_contract(d: &Decl) -> bool {
    d.head == DeclHead::Contract
        && d.members
            .iter()
            .any(|m| matches!(m, Member::Decl(h) if takes_self(h)))
}

pub(crate) fn type_contracts(
    infos: &[ModuleInfo],
    originals: &[Vec<Decl>],
) -> HashMap<(usize, String), Decl> {
    let mut out = HashMap::new();
    for (m, ds) in originals.iter().enumerate().take(infos.len()) {
        for d in ds.iter().filter(|d| is_type_contract(d)) {
            out.insert((m, d.name.name.clone()), d.clone());
        }
    }
    out
}

impl Expander<'_> {
    fn type_contract(&self, name: &str) -> Option<Decl> {
        let m = self.cur;
        [Some(m), self.imported_from(m, name), self.prelude]
            .into_iter()
            .flatten()
            .find_map(|t| self.type_contracts.get(&(t, name.to_string())).cloned())
    }

    pub(crate) fn unroll(&mut self, decls: &mut [Decl]) {
        for d in decls.iter_mut().filter(|d| is_type_contract(d)) {
            for m in &mut d.members {
                if let Member::Decl(h) = m {
                    if h.body.is_some() && !d.type_params.is_empty() {
                        self.diags.push(Diagnostic::error(
                            h.name.span,
                            "a contract with type parameters can't have default hooks yet",
                        ));
                    }
                    h.body = None;
                }
            }
        }
        for d in decls
            .iter_mut()
            .filter(|d| matches!(d.head, DeclHead::Record | DeclHead::Enum))
        {
            let Some(rel) = d.relation.clone() else {
                continue;
            };
            for target in rel.targets() {
                let TypeExprKind::Name { name, .. } = &target.kind else {
                    continue;
                };
                let Some(contract) = self.type_contract(&name.name) else {
                    continue;
                };
                for m in &contract.members {
                    let Member::Decl(hook) = m else {
                        continue;
                    };
                    let written = d
                        .members
                        .iter()
                        .any(|x| matches!(x, Member::Decl(f) if f.name.name == hook.name.name));
                    if written {
                        continue;
                    }
                    if hook.body.is_none() {
                        if self.derive_failed.contains(&d.name.name) || d.value.is_some() {
                            continue;
                        }
                        self.diags.push(
                            Diagnostic::error(
                                target.span,
                                format!(
                                    "`{}` implements `{}`, so it needs a method `{}`",
                                    d.name.name, name.name, hook.name.name
                                ),
                            )
                            .with_note("the contract has no default for it"),
                        );
                        continue;
                    }
                    if !contract.type_params.is_empty() {
                        continue;
                    }
                    if let Some(method) = self.copy_hook(hook, d, &name.name, target.span) {
                        d.members.push(Member::Decl(method));
                    }
                }
            }
        }
    }

    fn copy_hook(&mut self, hook: &Decl, record: &Decl, contract: &str, at: Span) -> Option<Decl> {
        let mut enc = Enc::user();
        let mut node = enc.decl(hook);
        let Origin::User { spans, .. } = enc.origin else {
            return None;
        };
        let prelude = hook.span.file == crate::driver::source::PRELUDE_FILE;
        let code = spans.clone();
        let mut spans: Vec<Span> = spans
            .into_iter()
            .map(|s| self.fresh(if prelude { at } else { s }))
            .collect();
        let tparams: Vec<String> = record
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let mut cx = Subst {
            record: &record.name.name,
            record_span: record.name.span,
            tparams: &tparams,
            spans: &mut spans,
            next_mark: &mut self.next_mark,
        };
        cx.node(&mut node);
        for (i, s) in spans.iter().enumerate() {
            let x = Expansion {
                macro_name: contract.to_string(),
                code: Some(code.get(i).copied().unwrap_or(hook.name.span)),
                at_use: None,
                op_span: None,
                contract: true,
            };
            self.expansions.insert(*s, x);
        }
        let mut dec = Dec {
            spans: &spans,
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
    fn node(&mut self, n: &mut Node) {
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
                std::iter::once(Node::leaf(Kind::Name, self.record, at))
                    .chain(self.tparams.iter().map(|p| {
                        Node::new(Kind::TName, "", vec![Node::leaf(Kind::Name, p, at)], at)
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
