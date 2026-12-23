use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::v;

impl Formatter<'_> {
    /// `[elem for x in xs if p]`: flat if it fits, otherwise the element
    /// and each clause on its own line.
    pub(crate) fn comprehension(
        &mut self,
        elem: v::Expr,
        clauses: &[v::Clause],
        end: usize,
    ) -> Doc {
        self.comprehension_in(("[", "]"), elem, clauses, end)
    }

    /// A comprehension in `[]`, or in `{}` when `elem` is a dict's pair.
    pub(crate) fn comprehension_in(
        &mut self,
        (open, close): (&str, &str),
        elem: v::Expr,
        clauses: &[v::Clause],
        end: usize,
    ) -> Doc {
        self.depth += 1;
        let mut inner = vec![Doc::SoftLine];
        self.all_before(elem.span().start, &mut inner);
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
            match *c {
                v::Clause::CompFor(f) => {
                    inner.push(text(format!("for {} in ", self.target_text(f.target()))));
                    inner.push(self.expr(f.iter(), end));
                }
                v::Clause::CompIf(i) => {
                    inner.push(text("if "));
                    inner.push(self.expr(i.cond(), end));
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
    pub(crate) fn target_text(&self, target: v::Target) -> String {
        match target {
            v::Target::Name(n) => n.to_string(),
            v::Target::Discard(_) => "_".into(),
            v::Target::Targets(ts) => ts
                .items()
                .map(|t| self.target_text(t))
                .collect::<Vec<_>>()
                .join(", "),
            v::Target::Hole(h) => self.hole_source(hole_index(h.text()), h.node().span),
        }
    }
}
