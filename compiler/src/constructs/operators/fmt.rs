use crate::constructs::operators::BinOp;
use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::{bin_op, v};

impl Formatter<'_> {
    pub(crate) fn binary(&mut self, e: v::Expr) -> Doc {
        let end = e.span().end;
        let mut first = e;
        let mut rest = Vec::new();
        // Flatten a left-associative chain of one precedence level:
        // `a + b - c` prints as one group that breaks before each operator.
        while let v::Expr::Binary(b) = first {
            let op = bin_op(b);
            let lhs = b.lhs();
            rest.push((op, b.op().span(), b.rhs()));
            let chains = |o: BinOp| level(o).is_some() && level(o) == level(op);
            match lhs {
                v::Expr::Binary(inner) if chains(bin_op(inner)) => first = lhs,
                _ => {
                    first = lhs;
                    break;
                }
            }
        }
        rest.reverse();
        let mut out = vec![self.expr(first, end)];
        for (op, op_span, rhs) in rest {
            self.break_before(op_span.start, &mut out);
            out.push(text(op.as_str()));
            let eol_pending = self.depth > 0
                && self
                    .peek()
                    .is_some_and(|c| !c.own_line && c.start < rhs.span().start);
            if eol_pending {
                self.eol_before(rhs.span().start, &mut out);
                out.push(Doc::HardLine);
            } else {
                out.push(text(" "));
            }
            out.push(self.expr(rhs, end));
        }
        group(out)
    }
}
