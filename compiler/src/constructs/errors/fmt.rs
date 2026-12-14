use crate::driver::span::Span;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::v;

impl Formatter<'_> {
    /// ` except err:` and its block (or the one statement written after the
    /// colon on the same line).
    pub(crate) fn except_clause(
        &mut self,
        s: v::Stmt,
        ex: v::Except,
        mut out: Vec<Doc>,
        limit: usize,
    ) -> Doc {
        out.push(text(" except"));
        if let Some(b) = ex.binding() {
            out.push(text(" "));
            out.push(text(b.text()));
        }
        out.push(text(":"));
        let col = column(self.src, s.span().start);
        let stmts: Vec<v::Stmt> = ex.block().stmts().collect();
        let one_line = match stmts.as_slice() {
            [only] => {
                let colon = self.find(ex.span().start, only.span().start, ":");
                !self.src[colon..only.span().start].contains('\n')
                    && !self.has_comment_in(Span {
                        start: colon,
                        end: only.span().start,
                        ..s.span()
                    })
            }
            _ => false,
        };
        if one_line {
            out.push(text(" "));
            out.push(self.stmt(stmts[0], limit));
        } else {
            self.body(ex.block(), col, limit, &mut out);
        }
        Doc::Concat(out)
    }

    /// `try:` and its `except` arms.
    pub(crate) fn try_stmt(
        &mut self,
        s: v::Stmt,
        body: v::Block,
        arms: &[v::ExceptArm],
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span().start);
        let mut out = vec![text("try:")];
        self.last_end = s.span().start + "try".len();
        let first_arm = arms.first().map_or(limit, |a| a.span().start);
        self.body(body, col, first_arm, &mut out);
        for (i, arm) in arms.iter().enumerate() {
            self.clause_leading(arm.span().start, &mut out);
            out.push(Doc::HardLine);
            out.push(text("except"));
            let mut from = arm.span().start + "except".len();
            if let Some(p) = arm.pattern() {
                out.push(text(" "));
                out.push(self.pattern(p));
                from = p.span().end;
            }
            if let Some(g) = arm.guard() {
                out.push(text(" if "));
                out.push(self.expr(g, g.span().end));
                from = g.span().end;
            }
            out.push(text(":"));
            self.last_end = from;
            let next = arms.get(i + 1).map_or(limit, |n| n.span().start);
            let stmts: Vec<v::Stmt> = arm.body().stmts().collect();
            let one_line = match stmts.as_slice() {
                [only] => {
                    let colon = self.find(from, only.span().start, ":");
                    !self.src[colon..only.span().start].contains('\n')
                        && !self.has_comment_in(Span {
                            start: colon,
                            end: only.span().start,
                            ..s.span()
                        })
                }
                _ => false,
            };
            if one_line {
                out.push(text(" "));
                out.push(self.stmt(stmts[0], next));
            } else {
                self.body(arm.body(), col, next, &mut out);
            }
        }
        Doc::Concat(out)
    }
}
