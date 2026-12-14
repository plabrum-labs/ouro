//! Control-flow analyses: return paths and unreachable code.
//!
//! - Every path of a function that returns a value reaches a `return`
//!   ("missing `return`", at the function header).
//! - A statement after one that always returns is unreachable.
//!
//! A statement that failed to parse may or may not return ([`Flow::Unknown`]),
//! so it never causes either diagnostic. Neither does an expression statement
//! whose type is unknown (such as `returnx`, an unknown name): the checker
//! passes their spans in as `unknown`.

use std::collections::HashSet;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::tree::{cases, head_span, v};

pub mod ast;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Control can reach the end.
    Falls,
    /// Every path returns.
    Exits,
    /// Depends on a statement that failed to parse.
    Unknown,
}

pub fn block_flow(block: v::Block, unknown: &HashSet<Span>) -> Flow {
    let mut flow = Flow::Falls;
    for stmt in block.stmts() {
        flow = match (flow, stmt_flow(stmt, unknown)) {
            (Flow::Exits, _) | (_, Flow::Exits) => Flow::Exits,
            (Flow::Unknown, _) | (_, Flow::Unknown) => Flow::Unknown,
            _ => Flow::Falls,
        };
    }
    flow
}

/// Exits when every one of `flows` does.
fn all_of(flows: impl Iterator<Item = Flow>) -> Flow {
    let mut all_exit = true;
    let mut any_falls = false;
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

/// The blocks a statement's paths go through, when it branches.
fn arms<'a>(stmt: v::Stmt<'a>) -> Vec<v::Block<'a>> {
    match stmt {
        v::Stmt::If(i) => i
            .branches()
            .map(|b| b.body())
            .chain(i.else_body())
            .collect(),
        v::Stmt::Match(m) => cases(m).iter().map(|a| a.body()).collect(),
        v::Stmt::Try(t) => std::iter::once(t.body())
            .chain(t.arms().map(|a| a.body()))
            .collect(),
        _ => Vec::new(),
    }
}

pub fn stmt_flow(stmt: v::Stmt, unknown: &HashSet<Span>) -> Flow {
    if unknown.contains(&stmt.span()) {
        return Flow::Unknown;
    }
    match stmt {
        v::Stmt::Return(_) | v::Stmt::Raise(_) => Flow::Exits,
        v::Stmt::StmtError(_) => Flow::Unknown,
        v::Stmt::If(i) => {
            let flows = i
                .branches()
                .map(|b| block_flow(b.body(), unknown))
                .chain(std::iter::once(
                    i.else_body()
                        .map_or(Flow::Falls, |b| block_flow(b, unknown)),
                ));
            all_of(flows)
        }
        // Every value reaches some arm (the checker proves it), so the
        // statement exits when every arm does.
        v::Stmt::Match(m) if cases(m).is_empty() => Flow::Unknown,
        // A `try` exits when the body and every handler do; no facts flow out.
        v::Stmt::Match(_) | v::Stmt::Try(_) => {
            all_of(arms(stmt).into_iter().map(|b| block_flow(b, unknown)))
        }
        v::Stmt::With(w) => block_flow(w.body(), unknown),
        v::Stmt::Let(_) | v::Stmt::Yield(_) | v::Stmt::Pass(_) | v::Stmt::ExprStmt(_) => {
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
pub fn unreachable(
    src: &str,
    block: v::Block,
    unknown: &HashSet<Span>,
    diags: &mut Vec<Diagnostic>,
) {
    let mut exit: Option<v::Stmt> = None;
    for stmt in block.stmts() {
        for b in arms(stmt) {
            unreachable(src, b, unknown, diags);
        }
        if let v::Stmt::Let(l) = stmt {
            if let Some(ex) = l.except() {
                unreachable(src, ex.block(), unknown, diags);
            }
        }
        match exit {
            Some(exiting) => {
                if matches!(stmt, v::Stmt::StmtError(_)) || unknown.contains(&stmt.span()) {
                    continue;
                }
                let why = match exiting {
                    v::Stmt::Return(_) => "this `return` always leaves the function",
                    v::Stmt::Raise(_) => "this `raise` always leaves the function",
                    v::Stmt::Try(_) => "every path of this `try` leaves the function",
                    v::Stmt::Match(_) => "every case of this `match` returns",
                    _ => "every branch of this `if` returns",
                };
                diags.push(
                    Diagnostic::error(first_line(src, stmt.span()), "unreachable code")
                        .with_primary_label("this code never runs")
                        .with_label(first_line(src, exiting.span()), why),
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
fn falloff<'a>(
    src: &str,
    block: v::Block<'a>,
    unknown: &HashSet<Span>,
    is_elif: &dyn Fn(Span) -> bool,
) -> Option<(Span, &'static str)> {
    const NO_CONDITION: &str =
        "when no condition of this `if` is true, the function ends without a `return`";
    let last = block.stmts().last()?;
    let falls = |blocks: Vec<v::Block<'a>>| {
        blocks
            .into_iter()
            .find(|&b| block_flow(b, unknown) == Flow::Falls)
    };
    match last {
        v::Stmt::If(i)
            if i.else_body().is_none()
                && i.branches()
                    .all(|b| block_flow(b.body(), unknown) == Flow::Exits) =>
        {
            Some((first_line(src, last.span()), NO_CONDITION))
        }
        v::Stmt::If(i) => {
            let falls = falls(arms(last))?;
            let found = falloff(src, falls, unknown, is_elif)?;
            // The `else` the `elif` macro makes: the chain is one `if`.
            let elif = i
                .else_body()
                .is_some_and(|e| e.span() == falls.span() && is_elif(e.span()));
            if elif && found.1 == NO_CONDITION {
                return Some((first_line(src, last.span()), NO_CONDITION));
            }
            Some(found)
        }
        v::Stmt::Match(_) | v::Stmt::Try(_) => {
            falls(arms(last)).and_then(|b| falloff(src, b, unknown, is_elif))
        }
        _ => Some((
            first_line(src, last.span()),
            "after this, the function ends without a `return`",
        )),
    }
}

/// "missing `return`" for a function that returns `ret` (a value type).
pub fn missing_return(
    src: &str,
    decl: v::DeclParts,
    body: v::Block,
    ret: &str,
    ret_span: Span,
    unknown: &HashSet<Span>,
    is_elif: &dyn Fn(Span) -> bool,
) -> Option<Diagnostic> {
    if block_flow(body, unknown) != Flow::Falls {
        return None;
    }
    let header = head_span(decl).to(ret_span);
    let mut d = Diagnostic::error(
        header,
        format!(
            "missing `return`: `{}` must return `{ret}` on every path",
            decl.name().text()
        ),
    );
    if let Some((span, why)) = falloff(src, body, unknown, is_elif) {
        d = d.with_label(span, why);
    }
    Some(d)
}

#[cfg(test)]
mod tests;
