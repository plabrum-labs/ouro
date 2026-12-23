use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::v;

impl Formatter<'_> {
    /// `yield e`, `name = yield e` or `_ = yield e`, without the line end.
    pub(crate) fn yield_parts(
        &mut self,
        target: Option<v::Target>,
        value: v::Expr,
        end: usize,
    ) -> Vec<Doc> {
        let mut out = Vec::new();
        match target {
            Some(v::Target::Name(n)) => out.push(text(format!("{n} = "))),
            Some(t) => out.push(text(format!("{} = ", self.target_text(t)))),
            None => {}
        }
        out.push(text("yield "));
        out.push(self.expr(value, end));
        out
    }

    /// `with call as name:` and its block.
    pub(crate) fn with_stmt(
        &mut self,
        s: v::Stmt,
        call: v::Expr,
        name: v::Target,
        body: v::Block,
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span().start);
        let mut out = vec![text("with ")];
        out.push(self.expr(call, call.span().end));
        out.push(text(match name {
            v::Target::Name(n) => format!(" as {n}:"),
            t => format!(" as {}:", self.target_text(t)),
        }));
        self.last_end = call.span().end;
        self.body(body, col, limit, &mut out);
        Doc::Concat(out)
    }
}
