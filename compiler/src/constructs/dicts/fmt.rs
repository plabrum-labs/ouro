use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::v;

impl Formatter<'_> {
    /// `key: value`, from the dict's pair node.
    pub(crate) fn pair(&mut self, pair: v::Expr, end: usize) -> Doc {
        match pair {
            v::Expr::Tuple(t) if t.items().len() == 2 => group(vec![
                self.expr(t.items().next().unwrap(), end),
                text(": "),
                self.expr(t.items().nth(1).unwrap(), end),
            ]),
            _ => self.expr(pair, end),
        }
    }
}
