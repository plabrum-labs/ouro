//! Keyword-argument names found by walking the module.

use super::*;

/// A keyword argument: its name, and the span of the called function's
/// name (`f` in `f(x=1)`, `m` in `inv.m(x=1)`).
pub(super) struct KwArg {
    pub(super) name: Span,
    pub(super) text: String,
    pub(super) func: Span,
}

fn walk(module: &Module) -> Vec<KwArg> {
    let mut out = Vec::new();
    for decl in all_decls(module) {
        if let Some(body) = &decl.body {
            block(body, &mut out);
        }
    }
    out
}

pub(super) fn keyword_args(module: &Module) -> Vec<KwArg> {
    let mut out = walk(module);
    out.retain(|k| !k.text.is_empty());
    out
}

/// Every method call `x.m(...)`: the span of `m`, and of the whole call.
pub(crate) fn method_calls(module: &Module) -> Vec<(Span, Span)> {
    walk(module)
        .into_iter()
        .filter(|k| k.text.is_empty())
        .map(|k| (k.name, k.func))
        .collect()
}

pub(super) fn block(b: &Block, out: &mut Vec<KwArg>) {
    for stmt in &b.stmts {
        match &stmt.kind {
            StmtKind::Let { value, except, .. } => {
                expr(value, out);
                if let Some(ex) = except {
                    block(&ex.block, out);
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Raise(Some(e)) | StmtKind::Expr(e) => {
                expr(e, out)
            }
            StmtKind::Try { body, arms, .. } => {
                block(body, out);
                for arm in arms {
                    if let Some(p) = &arm.pattern {
                        pattern(p, out);
                    }
                    if let Some(g) = &arm.guard {
                        expr(g, out);
                    }
                    block(&arm.body, out);
                }
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                for br in branches {
                    expr(&br.cond, out);
                    block(&br.body, out);
                }
                if let Some(b) = else_body {
                    block(b, out);
                }
            }
            StmtKind::Match { scrutinee, arms } => {
                expr(scrutinee, out);
                for arm in arms {
                    pattern(&arm.pattern, out);
                    if let Some(g) = &arm.guard {
                        expr(g, out);
                    }
                    block(&arm.body, out);
                }
            }
            StmtKind::Yield { value, .. } => expr(value, out),
            StmtKind::With { call, body, .. } => {
                expr(call, out);
                block(body, out);
            }
            StmtKind::Return(None) | StmtKind::Raise(None) | StmtKind::Pass | StmtKind::Error => {}
        }
    }
}

/// The `field=` names in constructor patterns.
pub(super) fn pattern(p: &Pattern, out: &mut Vec<KwArg>) {
    match &p.kind {
        PatternKind::Ctor {
            name,
            args: Some(args),
            ..
        } => {
            for a in args {
                if let Some(n) = &a.name {
                    out.push(KwArg {
                        name: n.span,
                        text: n.name.clone(),
                        func: name.span,
                    });
                }
                pattern(&a.pat, out);
            }
        }
        PatternKind::Or(ps) | PatternKind::Tuple(ps) => ps.iter().for_each(|x| pattern(x, out)),
        PatternKind::List { items, .. } => items.iter().for_each(|x| pattern(x, out)),
        PatternKind::As { pat, .. } | PatternKind::Paren(pat) => pattern(pat, out),
        _ => {}
    }
}

pub(super) fn expr(e: &Expr, out: &mut Vec<KwArg>) {
    match &e.kind {
        ExprKind::Call { func, args } => {
            expr(func, out);
            // An empty `text` marks a method call, not a keyword argument.
            if let ExprKind::Field { name, .. } = &func.kind {
                out.push(KwArg {
                    name: name.span,
                    text: String::new(),
                    func: e.span,
                });
            }
            for a in args {
                if let Some(kw) = &a.name {
                    let func = match &func.kind {
                        ExprKind::Field { name, .. } => name.span,
                        _ => func.span,
                    };
                    out.push(KwArg {
                        name: kw.span,
                        text: kw.name.clone(),
                        func,
                    });
                }
                expr(&a.value, out);
            }
        }
        ExprKind::Field { base, .. } => expr(base, out),
        ExprKind::Index { base, index } => {
            expr(base, out);
            expr(index, out);
        }
        ExprKind::Slice { base, lo, hi } => {
            expr(base, out);
            for x in lo.iter().chain(hi) {
                expr(x, out);
            }
        }
        ExprKind::Paren(inner) | ExprKind::Unary { operand: inner, .. } => expr(inner, out),
        ExprKind::Binary { lhs, rhs, .. } => {
            expr(lhs, out);
            expr(rhs, out);
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => {
            expr(then, out);
            expr(cond, out);
            expr(otherwise, out);
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(e, _) = p {
                    expr(e, out);
                }
            }
        }
        ExprKind::Spread(x) => expr(x, out),
        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Dict(items) => {
            for e in items {
                expr(e, out);
            }
        }
        ExprKind::Lambda(l) => expr(&l.body, out),
        ExprKind::Quote(q) => q.holes.iter().for_each(|h| expr(&h.expr, out)),
        ExprKind::Hole(_) => {}
        ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
            for c in clauses {
                match c {
                    CompClause::For { iter: e, .. } | CompClause::If { cond: e, .. } => {
                        expr(e, out)
                    }
                }
            }
            expr(elem, out);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Name(_)
        | ExprKind::Error => {}
    }
}
