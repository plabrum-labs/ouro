//! Contracts for types: a record that implements one gets a copy of each
//! default hook it doesn't write itself, with `Self` made the record and
//! `[... for f in fields(Self)]` unrolled into one element per field.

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
                let TypeExprKind::Name { name, args } = &target.kind else {
                    continue;
                };
                if !args.is_empty() {
                    continue;
                }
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
                        if self.derive_failed.contains(&d.name.name) {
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
        let fields: Vec<(String, Span)> = record
            .members
            .iter()
            .filter_map(|m| match m {
                Member::Field(f) => Some((f.name.name.clone(), f.span)),
                _ => None,
            })
            .collect();
        let tparams: Vec<String> = record
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let mut errs: Vec<(i64, String)> = Vec::new();
        let mut cx = Subst {
            record: &record.name.name,
            record_span: record.name.span,
            tparams: &tparams,
            fields: &fields,
            spans: &mut spans,
            errs: &mut errs,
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
        let note = format!(
            "in the default `{}` of `{contract}`, for `{}`",
            hook.name.name, record.name.name
        );
        for (at_node, msg) in errs {
            let span = spans.get(at_node as usize).copied().unwrap_or(at);
            self.diags
                .push(Diagnostic::error(span, msg).with_note(note.clone()));
        }
        let mut dec = Dec {
            spans: &spans,
            saved: &[],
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
    fields: &'a [(String, Span)],
    spans: &'a mut Vec<Span>,
    errs: &'a mut Vec<(i64, String)>,
    next_mark: &'a mut u32,
}

fn is_name(n: Option<&Node>, text: &str) -> bool {
    n.is_some_and(|n| n.kind == "name" && n.text == text)
}

/// `fields(Self)`, `type_name(Self)`: a call of `func` on `Self`.
fn on_self(n: &Node, func: &str) -> bool {
    n.kind == "call"
        && n.children.len() == 2
        && is_name(n.children.first(), func)
        && n.children[1].kind == "arg"
        && n.children[1].text.is_empty()
        && is_name(n.children[1].children.first(), "Self")
}

impl Subst<'_> {
    fn node(&mut self, n: &mut Node) {
        if n.kind == "name" && n.text == "Self" && n.children.is_empty() {
            n.text = self.record.to_string();
            n.at = self.at(self.record_span);
            return;
        }
        if n.kind == "t_name" && n.text == "Self" && n.children.is_empty() {
            // The record's name, so that it resolves where the record is.
            let at = self.at(self.record_span);
            n.text = self.record.to_string();
            n.at = at;
            n.children = self
                .tparams
                .iter()
                .map(|p| Node::leaf("t_name", p, at))
                .collect();
            return;
        }
        if on_self(n, "type_name") {
            *n = Node::leaf("str", self.record, n.at);
            return;
        }
        if n.kind == "comp" && n.children.len() == 2 {
            let clause = &n.children[1];
            if clause.kind == "comp_for"
                && clause
                    .children
                    .first()
                    .is_some_and(|c| on_self(c, "fields"))
            {
                let var = clause.text.clone();
                let elem = n.children[0].clone();
                let mut items = Vec::new();
                for (name, span) in self.fields {
                    let mut copy = elem.clone();
                    let at = self.at(*span);
                    self.field(&mut copy, &var, name, at);
                    self.node(&mut copy);
                    items.push(copy);
                }
                *n = Node::new("list", "", items, n.at);
                return;
            }
        }
        if on_self(n, "fields") {
            self.errs.push((
                n.at,
                "`fields(Self)` is only unrolled as the list of a comprehension, as in `[f.name for f in fields(Self)]`".into(),
            ));
            return;
        }
        for c in &mut n.children {
            self.node(c);
        }
    }

    /// Inside the element for field `name`: `f.name` is its name and
    /// `f.get(x)` is `x.<name>`.
    fn field(&mut self, n: &mut Node, var: &str, name: &str, at: i64) {
        if n.kind == "field" && n.text == "name" && is_name(n.children.first(), var) {
            *n = Node::leaf("str", name, at);
            return;
        }
        if n.kind == "call"
            && n.children.len() == 2
            && n.children[0].kind == "field"
            && n.children[0].text == "get"
            && is_name(n.children[0].children.first(), var)
            && n.children[1].kind == "arg"
        {
            let mut value = n.children[1]
                .children
                .first()
                .cloned()
                .unwrap_or_else(|| Node::leaf("absent", "", n.at));
            self.field(&mut value, var, name, at);
            *n = Node::new("field", name, vec![value], at);
            return;
        }
        if n.kind == "name" && n.text == var {
            self.errs.push((
                n.at,
                format!("`{var}` can only be used as `{var}.name` or `{var}.get(value)`"),
            ));
            return;
        }
        for c in &mut n.children {
            self.field(c, var, name, at);
        }
    }

    fn at(&mut self, span: Span) -> i64 {
        *self.next_mark += 1;
        self.spans.push(span.marked(*self.next_mark));
        self.spans.len() as i64 - 1
    }
}
