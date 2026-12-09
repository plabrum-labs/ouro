use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;

impl Formatter<'_> {
    /// `[elem for x in xs if p]`: flat if it fits, otherwise the element
    /// and each clause on its own line.
    pub(crate) fn comprehension(&mut self, elem: &Expr, clauses: &[CompClause], end: usize) -> Doc {
        self.comprehension_in(("[", "]"), elem, clauses, end)
    }

    /// A comprehension in `[]`, or in `{}` when `elem` is a dict's pair.
    pub(crate) fn comprehension_in(
        &mut self,
        (open, close): (&str, &str),
        elem: &Expr,
        clauses: &[CompClause],
        end: usize,
    ) -> Doc {
        self.depth += 1;
        let mut inner = vec![Doc::SoftLine];
        self.all_before(elem.span.start, &mut inner);
        inner.push(if open == "{" {
            self.pair(elem, end)
        } else {
            self.expr(elem, end)
        });
        for c in clauses {
            let span = c.span();
            self.eol_before(span.start, &mut inner);
            inner.push(Doc::Line);
            self.all_before(span.start, &mut inner);
            match c {
                CompClause::For { target, iter, .. } => {
                    inner.push(text(format!("for {} in ", self.target_text(target))));
                    inner.push(self.expr(iter, end));
                }
                CompClause::If { cond, .. } => {
                    inner.push(text("if "));
                    inner.push(self.expr(cond, end));
                }
            }
            self.trailing_eol(span.end, end, &mut inner);
        }
        self.eol_before(end - 1, &mut inner);
        self.all_before(end - 1, &mut inner);
        self.depth -= 1;
        group(vec![
            text(open),
            Doc::Indent(inner),
            Doc::SoftLine,
            text(close),
        ])
    }
}

impl Formatter<'_> {
    /// `a`, `_` or `a, b`.
    pub(crate) fn target_text(&self, target: &BindTarget) -> String {
        match target {
            BindTarget::Name(n) => n.name.clone(),
            BindTarget::Discard(_) => "_".into(),
            BindTarget::Tuple(items, _) => items
                .iter()
                .map(|t| self.target_text(t))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}
