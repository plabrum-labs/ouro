use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;

impl Formatter<'_> {
    /// `name = value` in a `module` or `posting`.
    pub(crate) fn constant(&mut self, c: &Const) -> Doc {
        let mut out = vec![text(&c.name.name), text(" = ")];
        out.push(self.expr(&c.value, c.span.end));
        self.last_end = c.span.end;
        self.stmt_eol(c.span.end, &mut out);
        Doc::Concat(out)
    }
}
