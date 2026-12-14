//! The flow analyses on the AST, which codegen reads until it moves to the tree.

use std::collections::HashSet;

use super::Flow;
use crate::driver::span::Span;
use crate::pipeline::ast::*;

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
