use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::*;

impl Formatter<'_> {
    /// `yield e`, `name = yield e` or `_ = yield e`, without the line end.
    pub(crate) fn yield_parts(
        &mut self,
        target: Option<&BindTarget>,
        value: &Expr,
        end: usize,
    ) -> Vec<Doc> {
        let mut out = Vec::new();
        match target {
            Some(BindTarget::Name(n)) => out.push(text(format!("{} = ", n.name))),
            Some(BindTarget::Discard(_) | BindTarget::Tuple(..)) => out.push(text("_ = ")),
            None => {}
        }
        out.push(text("yield "));
        out.push(self.expr(value, end));
        out
    }

    /// `with call as name:` and its block.
    pub(crate) fn with_stmt(
        &mut self,
        s: &Stmt,
        call: &Expr,
        name: &BindTarget,
        body: &Block,
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span.start);
        let mut out = vec![text("with ")];
        out.push(self.expr(call, call.span.end));
        out.push(text(match name {
            BindTarget::Name(n) => format!(" as {}:", n.name),
            BindTarget::Discard(_) | BindTarget::Tuple(..) => " as _:".to_string(),
        }));
        self.last_end = call.span.end;
        self.body(body, col, limit, &mut out);
        Doc::Concat(out)
    }
}
