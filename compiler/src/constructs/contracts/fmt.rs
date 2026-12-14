use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;
use crate::pipeline::tree::v;

impl Formatter<'_> {
    /// `name = value` in a `module` or `posting`.
    pub(crate) fn constant(&mut self, c: v::Const) -> Doc {
        let end = c.span().end;
        let mut out = vec![text(c.name().text()), text(" = ")];
        out.push(self.expr(c.value(), end));
        self.last_end = end;
        self.stmt_eol(end, &mut out);
        Doc::Concat(out)
    }
}
