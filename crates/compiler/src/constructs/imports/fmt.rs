use crate::constructs::imports::{Import, ImportKind};
use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::*;

impl Formatter<'_> {
    /// `import a.b` or `from a.b import x, y`.
    pub(crate) fn import(&mut self, imp: &Import) -> Doc {
        let mut out = vec![match &imp.kind {
            ImportKind::Module(path) => text(format!("import {}", path.dotted())),
            ImportKind::From { path, names } => {
                // Flat if it fits; otherwise the parenthesized form, one name
                // per line with a trailing comma.
                let end = imp.span.end;
                self.depth += 1;
                let mut inner = Vec::new();
                for (i, n) in names.iter().enumerate() {
                    if i > 0 {
                        inner.push(text(","));
                    }
                    self.eol_before(n.span.start, &mut inner);
                    inner.push(if i == 0 { Doc::SoftLine } else { Doc::Line });
                    self.all_before(n.span.start, &mut inner);
                    inner.push(text(&n.name));
                    self.trailing_eol(n.span.end, end, &mut inner);
                }
                inner.push(Doc::IfBreak(","));
                self.eol_before(end, &mut inner);
                self.all_before(end, &mut inner);
                self.depth -= 1;
                group(vec![
                    text(format!("from {} import ", path.dotted())),
                    Doc::IfBreak("("),
                    Doc::Indent(inner),
                    Doc::SoftLine,
                    Doc::IfBreak(")"),
                ])
            }
        }];
        while self.peek().is_some_and(|c| c.start < imp.span.end) {
            self.take();
        }
        self.last_end = imp.span.end;
        self.stmt_eol(imp.span.end, &mut out);
        Doc::Concat(out)
    }
}
