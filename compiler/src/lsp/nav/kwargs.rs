//! Keyword-argument names found by walking the module.

use super::*;
use crate::pipeline::tree::subexprs;

/// A keyword argument: its name, and the span of the called function's
/// name (`f` in `f(x=1)`, `m` in `inv.m(x=1)`).
pub(super) struct KwArg {
    pub(super) name: Span,
    pub(super) text: String,
    pub(super) func: Span,
}

fn walk(tree: &[Node]) -> Vec<KwArg> {
    let mut out = Vec::new();
    for decl in all_decls(tree) {
        if let Some(body) = decl.body() {
            block(body, &mut out);
        }
    }
    out
}

pub(super) fn keyword_args(tree: &[Node]) -> Vec<KwArg> {
    let mut out = walk(tree);
    out.retain(|k| !k.text.is_empty());
    out
}

/// Every method call `x.m(...)`: the span of `m`, and of the whole call.
pub(crate) fn method_calls(tree: &[Node]) -> Vec<(Span, Span)> {
    walk(tree)
        .into_iter()
        .filter(|k| k.text.is_empty())
        .map(|k| (k.name, k.func))
        .collect()
}

fn block(b: v::Block, out: &mut Vec<KwArg>) {
    for stmt in b.stmts() {
        match stmt {
            v::Stmt::Let(l) => {
                expr(l.value(), out);
                if let Some(ex) = l.except() {
                    block(ex.block(), out);
                }
            }
            v::Stmt::Return(r) => r.value().into_iter().for_each(|e| expr(e, out)),
            v::Stmt::Raise(r) => r.value().into_iter().for_each(|e| expr(e, out)),
            v::Stmt::ExprStmt(e) => expr(e.expr(), out),
            v::Stmt::Try(t) => {
                block(t.body(), out);
                for arm in t.arms() {
                    if let Some(p) = arm.pattern() {
                        pattern(p, out);
                    }
                    if let Some(g) = arm.guard() {
                        expr(g, out);
                    }
                    block(arm.body(), out);
                }
            }
            v::Stmt::If(i) => {
                for br in i.branches() {
                    expr(br.cond(), out);
                    block(br.body(), out);
                }
                if let Some(b) = i.else_body() {
                    block(b, out);
                }
            }
            v::Stmt::Match(m) => {
                expr(m.scrutinee(), out);
                for arm in m.arms() {
                    let v::Arm::Case(arm) = arm else { continue };
                    pattern(arm.pattern(), out);
                    if let Some(g) = arm.guard() {
                        expr(g, out);
                    }
                    block(arm.body(), out);
                }
            }
            v::Stmt::Yield(y) => expr(y.value(), out),
            v::Stmt::With(w) => {
                expr(w.call(), out);
                block(w.body(), out);
            }
            v::Stmt::Pass(_) | v::Stmt::StmtError(_) => {}
        }
    }
}

/// The `field=` names in constructor patterns.
fn pattern(p: v::Pattern, out: &mut Vec<KwArg>) {
    match p {
        v::Pattern::PCtor(c) => {
            for a in c.args().into_iter().flat_map(|a| a.items()) {
                if let Some(n) = a.name() {
                    out.push(KwArg {
                        name: n.span(),
                        text: n.text().to_string(),
                        func: c.name().span(),
                    });
                }
                pattern(a.pattern(), out);
            }
        }
        v::Pattern::POr(o) => o.alts().for_each(|x| pattern(x, out)),
        v::Pattern::PTuple(t) => t.items().for_each(|x| pattern(x, out)),
        v::Pattern::PList(l) => l.items().items().for_each(|x| pattern(x, out)),
        v::Pattern::PAs(a) => pattern(a.pattern(), out),
        v::Pattern::PParen(x) => pattern(x.inner(), out),
        _ => {}
    }
}

fn expr(e: v::Expr, out: &mut Vec<KwArg>) {
    let v::Expr::Call(c) = e else {
        subexprs(e).into_iter().for_each(|x| expr(x, out));
        return;
    };
    let func = c.func();
    expr(func, out);
    // An empty `text` marks a method call, not a keyword argument.
    let callee = match func {
        v::Expr::Attr(a) => {
            out.push(KwArg {
                name: a.name().span(),
                text: String::new(),
                func: e.span(),
            });
            a.name().span()
        }
        _ => func.span(),
    };
    for a in c.args() {
        if let Some(kw) = a.name() {
            out.push(KwArg {
                name: kw.span(),
                text: kw.text().to_string(),
                func: callee,
            });
        }
        expr(a.value(), out);
    }
}
