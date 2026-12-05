use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;

impl Formatter<'_> {
    pub(crate) fn binary(&mut self, e: &Expr) -> Doc {
        let end = e.span.end;
        let mut first = e;
        let mut rest = Vec::new();
        // Flatten a left-associative chain of one precedence level:
        // `a + b - c` prints as one group that breaks before each operator.
        while let ExprKind::Binary {
            op,
            op_span,
            lhs,
            rhs,
        } = &first.kind
        {
            rest.push((*op, *op_span, &**rhs));
            let chains = |o: BinOp| level(o).is_some() && level(o) == level(*op);
            match &lhs.kind {
                ExprKind::Binary { op: inner, .. } if chains(*inner) => first = lhs,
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
                    .is_some_and(|c| !c.own_line && c.start < rhs.span.start);
            if eol_pending {
                self.eol_before(rhs.span.start, &mut out);
                out.push(Doc::HardLine);
            } else {
                out.push(text(" "));
            }
            out.push(self.expr(rhs, end));
        }
        group(out)
    }
}
