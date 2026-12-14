use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::v;

impl Formatter<'_> {
    pub(crate) fn if_stmt(
        &mut self,
        s: v::Stmt,
        branches: &[v::Branch],
        else_body: Option<v::Block>,
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span().start);
        let last_body_end = branches
            .last()
            .map_or(s.span().start, |b| b.body().span().end);
        let else_kw = else_body.map(|b| self.find(last_body_end, b.span().start, "else"));
        let mut out = Vec::new();
        for (i, b) in branches.iter().enumerate() {
            if i > 0 {
                self.clause_leading(b.span().start, &mut out);
                out.push(Doc::HardLine);
            }
            out.push(text(if i == 0 { "if " } else { "elif " }));
            out.push(self.expr(b.cond(), b.cond().span().end));
            out.push(text(":"));
            self.last_end = b.cond().span().end;
            let next = branches
                .get(i + 1)
                .map(|n| n.span().start)
                .or(else_kw)
                .unwrap_or(limit);
            self.body(b.body(), col, next, &mut out);
        }
        if let (Some(body), Some(kw)) = (else_body, else_kw) {
            self.clause_leading(kw, &mut out);
            out.push(Doc::HardLine);
            out.push(text("else:"));
            self.last_end = kw + "else".len();
            self.body(body, col, limit, &mut out);
        }
        Doc::Concat(out)
    }
}
