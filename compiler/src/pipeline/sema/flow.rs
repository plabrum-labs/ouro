//! Control-flow analyses: return paths and unreachable code.
//!
//! - Every path of a function that returns a value reaches a `return`
//!   ("missing `return`", at the function header).
//! - A statement after one that always returns is unreachable.
//!
//! A [`StmtKind::Error`] may or may not return ([`Flow::Unknown`]), so it
//! never causes either diagnostic. Neither does an expression statement
//! whose type is unknown (such as `returnx`, an unknown name): the checker
//! passes their spans in as `unknown`.

use std::collections::HashSet;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Control can reach the end.
    Falls,
    /// Every path returns.
    Exits,
    /// Depends on a statement that failed to parse.
    Unknown,
}

pub fn block_flow(block: &Block, unknown: &HashSet<Span>) -> Flow {
    let mut flow = Flow::Falls;
    for stmt in &block.stmts {
        flow = match (flow, stmt_flow(stmt, unknown)) {
            (Flow::Exits, _) | (_, Flow::Exits) => Flow::Exits,
            (Flow::Unknown, _) | (_, Flow::Unknown) => Flow::Unknown,
            _ => Flow::Falls,
        };
    }
    flow
}

pub fn stmt_flow(stmt: &Stmt, unknown: &HashSet<Span>) -> Flow {
    if unknown.contains(&stmt.span) {
        return Flow::Unknown;
    }
    match &stmt.kind {
        StmtKind::Return(_) | StmtKind::Raise(_) => Flow::Exits,
        StmtKind::Error => Flow::Unknown,
        StmtKind::If {
            branches,
            else_body,
        } => {
            let arms =
                branches
                    .iter()
                    .map(|b| block_flow(&b.body, unknown))
                    .chain(std::iter::once(
                        else_body
                            .as_ref()
                            .map_or(Flow::Falls, |b| block_flow(b, unknown)),
                    ));
            let mut all_exit = true;
            let mut any_falls = false;
            for f in arms {
                all_exit &= f == Flow::Exits;
                any_falls |= f == Flow::Falls;
            }
            if all_exit {
                Flow::Exits
            } else if any_falls {
                Flow::Falls
            } else {
                Flow::Unknown
            }
        }
        StmtKind::Match { arms, .. } => {
            // Every value reaches some arm (the checker proves it), so the
            // statement exits when every arm does.
            if arms.is_empty() {
                return Flow::Unknown;
            }
            let mut all_exit = true;
            let mut any_falls = false;
            for arm in arms {
                let f = block_flow(&arm.body, unknown);
                all_exit &= f == Flow::Exits;
                any_falls |= f == Flow::Falls;
            }
            if all_exit {
                Flow::Exits
            } else if any_falls {
                Flow::Falls
            } else {
                Flow::Unknown
            }
        }
        StmtKind::Try { body, arms, .. } => {
            // Exits when the body and every handler do; no facts flow out.
            let mut all_exit = true;
            let mut any_falls = false;
            let flows = std::iter::once(block_flow(body, unknown))
                .chain(arms.iter().map(|a| block_flow(&a.body, unknown)));
            for f in flows {
                all_exit &= f == Flow::Exits;
                any_falls |= f == Flow::Falls;
            }
            if all_exit {
                Flow::Exits
            } else if any_falls {
                Flow::Falls
            } else {
                Flow::Unknown
            }
        }
        StmtKind::With { body, .. } => block_flow(body, unknown),
        StmtKind::Let { .. } | StmtKind::Yield { .. } | StmtKind::Pass | StmtKind::Expr(_) => {
            Flow::Falls
        }
    }
}

/// The first line of `span`'s text, so labels on multi-line statements stay
/// readable.
fn first_line(src: &str, span: Span) -> Span {
    let text = &src[span.start..span.end];
    let len = text.find('\n').unwrap_or(text.len());
    Span::new(
        span.file,
        span.start,
        span.start + text[..len].trim_end().len(),
    )
}

/// Report unreachable statements in `block` and every block nested in it.
pub fn unreachable(src: &str, block: &Block, unknown: &HashSet<Span>, diags: &mut Vec<Diagnostic>) {
    let mut exit: Option<&Stmt> = None;
    for stmt in &block.stmts {
        match &stmt.kind {
            StmtKind::If {
                branches,
                else_body,
            } => {
                for b in branches {
                    unreachable(src, &b.body, unknown, diags);
                }
                if let Some(body) = else_body {
                    unreachable(src, body, unknown, diags);
                }
            }
            StmtKind::Match { arms, .. } => {
                for arm in arms {
                    unreachable(src, &arm.body, unknown, diags);
                }
            }
            StmtKind::Try { body, arms, .. } => {
                unreachable(src, body, unknown, diags);
                for arm in arms {
                    unreachable(src, &arm.body, unknown, diags);
                }
            }
            StmtKind::Let {
                except: Some(ex), ..
            } => unreachable(src, &ex.block, unknown, diags),
            _ => {}
        }
        match exit {
            Some(exiting) => {
                if stmt.kind == StmtKind::Error || unknown.contains(&stmt.span) {
                    continue;
                }
                let why = match exiting.kind {
                    StmtKind::Return(_) => "this `return` always leaves the function",
                    StmtKind::Raise(_) => "this `raise` always leaves the function",
                    StmtKind::Try { .. } => "every path of this `try` leaves the function",
                    StmtKind::Match { .. } => "every case of this `match` returns",
                    _ => "every branch of this `if` returns",
                };
                diags.push(
                    Diagnostic::error(first_line(src, stmt.span), "unreachable code")
                        .with_primary_label("this code never runs")
                        .with_label(first_line(src, exiting.span), why),
                );
                return;
            }
            None if stmt_flow(stmt, unknown) == Flow::Exits => exit = Some(stmt),
            None => {}
        }
    }
}

/// Where a function body can fall off its end, for the "missing `return`"
/// label: the statement after which control reaches the end.
fn falloff(
    src: &str,
    block: &Block,
    unknown: &HashSet<Span>,
    is_elif: &dyn Fn(&Block) -> bool,
) -> Option<(Span, &'static str)> {
    const NO_CONDITION: &str =
        "when no condition of this `if` is true, the function ends without a `return`";
    let last = block.stmts.last()?;
    match &last.kind {
        StmtKind::If {
            branches,
            else_body: None,
        } if branches
            .iter()
            .all(|b| block_flow(&b.body, unknown) == Flow::Exits) =>
        {
            Some((first_line(src, last.span), NO_CONDITION))
        }
        StmtKind::If {
            branches,
            else_body,
        } => {
            let falls = branches
                .iter()
                .map(|b| &b.body)
                .chain(else_body)
                .find(|b| block_flow(b, unknown) == Flow::Falls)?;
            let found = falloff(src, falls, unknown, is_elif)?;
            // The `else` the `elif` macro makes: the chain is one `if`.
            let elif = else_body
                .as_ref()
                .is_some_and(|e| std::ptr::eq(e, falls) && is_elif(e));
            if elif && found.1 == NO_CONDITION {
                return Some((first_line(src, last.span), NO_CONDITION));
            }
            Some(found)
        }
        StmtKind::Match { arms, .. } => arms
            .iter()
            .map(|a| &a.body)
            .find(|b| block_flow(b, unknown) == Flow::Falls)
            .and_then(|b| falloff(src, b, unknown, is_elif)),
        StmtKind::Try { body, arms, .. } => std::iter::once(body)
            .chain(arms.iter().map(|a| &a.body))
            .find(|b| block_flow(b, unknown) == Flow::Falls)
            .and_then(|b| falloff(src, b, unknown, is_elif)),
        _ => Some((
            first_line(src, last.span),
            "after this, the function ends without a `return`",
        )),
    }
}

/// "missing `return`" for a function that returns `ret` (a value type).
pub fn missing_return(
    src: &str,
    decl: &Decl,
    body: &Block,
    ret: &str,
    ret_span: Span,
    unknown: &HashSet<Span>,
    is_elif: &dyn Fn(&Block) -> bool,
) -> Option<Diagnostic> {
    if block_flow(body, unknown) != Flow::Falls {
        return None;
    }
    let header = decl.head_span.to(ret_span);
    let mut d = Diagnostic::error(
        header,
        format!(
            "missing `return`: `{}` must return `{ret}` on every path",
            decl.name.name
        ),
    );
    if let Some((span, why)) = falloff(src, body, unknown, is_elif) {
        d = d.with_label(span, why);
    }
    Some(d)
}

#[cfg(test)]
mod tests;
