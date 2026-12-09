use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;

impl Formatter<'_> {
    /// `key: value`, from the dict's pair node.
    pub(crate) fn pair(&mut self, pair: &Expr, end: usize) -> Doc {
        match &pair.kind {
            ExprKind::Tuple(kv) if kv.len() == 2 => group(vec![
                self.expr(&kv[0], end),
                text(": "),
                self.expr(&kv[1], end),
            ]),
            _ => self.expr(pair, end),
        }
    }
}
