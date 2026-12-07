//! `return` and `if`/`elif`/`else`, and the `bool` rule for conditions.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::flow;
use crate::pipeline::sema::types::*;

impl Checker<'_> {
    pub(crate) fn return_stmt(&mut self, span: Span, value: Option<&Expr>) {
        let Some(func) = &self.func else { return };
        let (name, ret, ret_span) = (func.name.clone(), func.ret.clone(), func.ret_span);
        if func.lends == Some(true) {
            self.lending_return(span, value);
            return;
        }
        match value {
            None if ret.is_error() || ret == Type::None => {}
            None => self.err(
                Diagnostic::error(span, "this `return` needs a value")
                    .with_primary_label(format!("`{name}` returns `{ret}`")),
            ),
            Some(e) if self.in_listing() => self.listing_return(e, &ret),
            Some(e) if ret == Type::None => {
                let t = self.synth(e);
                if !t.is_error() && t != Type::None {
                    let mut d = Diagnostic::error(
                        e.span,
                        format!("`{name}` returns `None`, so this `return` can't have a value"),
                    )
                    .with_primary_label(format!("this is `{t}`"));
                    if let Some(rs) = ret_span {
                        d = d.with_label(rs, "the return type is declared here");
                    }
                    self.err(d.with_note(format!(
                        "write a bare `return`, or change the return type to `-> {t}`"
                    )));
                }
            }
            Some(e) => self.check(e, &ret, &Ctx::Return),
        }
    }

    pub(crate) fn if_stmt(&mut self, branches: &[CondBlock], else_body: Option<&Block>) {
        let mark = self.narrow.len();
        // Facts that hold at the start of each arm that may fall through.
        let mut falls: Vec<Facts> = Vec::new();
        // Facts known because every earlier condition was false.
        let mut prior_false: Facts = Vec::new();
        for b in branches {
            self.narrow.extend(prior_false.iter().cloned());
            self.condition(&b.cond);
            let (when_true, when_false) = self.facts(&b.cond);
            self.narrow.extend(when_true.iter().cloned());
            self.block(&b.body);
            self.narrow.truncate(mark);
            if flow::block_flow(&b.body, &self.unknown_stmts) != flow::Flow::Exits {
                let mut entry = prior_false.clone();
                entry.extend(when_true);
                falls.push(entry);
            }
            prior_false.extend(when_false);
        }
        match else_body {
            Some(body) => {
                self.narrow.extend(prior_false.iter().cloned());
                let inside = self.block_facts(body);
                self.narrow.truncate(mark);
                if flow::block_flow(body, &self.unknown_stmts) != flow::Flow::Exits {
                    prior_false.extend(inside);
                    falls.push(prior_false);
                }
            }
            None => falls.push(prior_false),
        }
        // After the `if`, a fact holds if it holds in every arm that can
        // fall through: `if x is None: return` leaves `x` narrowed.
        if let Some((first, rest)) = falls.split_first() {
            let common: Facts = first
                .iter()
                .filter(|f| rest.iter().all(|r| r.contains(f)))
                .cloned()
                .collect();
            self.narrow.extend(common);
        }
    }

    pub(crate) fn condition(&mut self, cond: &Expr) {
        let t = self.synth(cond);
        if t.is_error() || t == Type::Bool {
            return;
        }
        let x = self.short(cond, "x");
        let suggestion = match &t {
            Type::Int => format!("; compare explicitly, as in `{x} != 0`"),
            Type::Str => format!("; compare explicitly, as in `{x} != \"\"`"),
            Type::Optional(_) => format!("; test for a value with `{x} is not None`"),
            Type::List(_) => format!("; test for elements with `len({x}) > 0`"),
            _ => String::new(),
        };
        self.err(
            Diagnostic::error(
                cond.span,
                format!("a condition must be `bool`, found `{t}`"),
            )
            .with_note(format!("{NO_TRUTHINESS}{suggestion}")),
        );
    }
}
