use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;
use crate::pipeline::fmt::{blank_lines, column};
use crate::pipeline::tree::{relation, v};

impl Formatter<'_> {
    /// `enum Name[T] implements Eq:` and its cases, one per line.
    pub(crate) fn enum_decl(&mut self, d: v::DeclParts, limit: usize) -> Doc {
        let name = self.name_text(d.name());
        let mut out = vec![text("enum "), name];
        out.push(self.type_params(d));
        self.last_end = self.last_end.max(d.name().span().end);
        if let Some(rel) = relation(d) {
            out.push(text(" implements "));
            for (i, t) in rel.targets().enumerate() {
                if i > 0 {
                    out.push(text(", "));
                }
                out.push(self.type_expr(t));
            }
            self.last_end = rel.span().end;
        }
        out.push(text(":"));
        let header_col = column(self.src, d.span().start);
        if let Some(first) = d.variants().items().next() {
            self.eol_before(first.span().start, &mut out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for v in d.variants().items() {
            self.leading(v.span().start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, v.span().start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            items.push(self.variant(v));
        }
        let members: Vec<v::Member> = d.members().items().collect();
        for (i, &m) in members.iter().enumerate() {
            if !matches!(m, v::Member::Decl(_) | v::Member::Hole(_)) {
                continue;
            }
            self.leading(m.span().start, &mut items, &mut first);
            if !first {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = members.get(i + 1).map_or(limit, |n| n.span().start);
            items.push(self.decl(v::DeclParts(m.node()), next));
        }
        self.trailing_block_comments(header_col, limit, &mut items);
        out.push(Doc::Indent(items));
        Doc::Concat(out)
    }

    /// `Name` or `Name(field: Type, ...)`.
    pub(crate) fn variant(&mut self, v: v::Variant) -> Doc {
        let mut out = vec![text(v.name().text())];
        if v.parens().is_some() {
            let fields: Vec<v::Field> = v.fields().items().collect();
            if fields.is_empty() {
                out.push(text("()"));
            } else {
                let after = fields.last().unwrap().span().end;
                let close = self.find(after, v.span().end, ")");
                out.push(self.list(
                    "(",
                    ")",
                    &fields,
                    close,
                    close + 1,
                    true,
                    |f| f.span(),
                    |f, field| {
                        Doc::Concat(vec![
                            text(field.name().text()),
                            text(": "),
                            f.type_expr(field.ty()),
                        ])
                    },
                ));
            }
        }
        self.last_end = v.span().end;
        self.stmt_eol(v.span().end, &mut out);
        Doc::Concat(out)
    }
}
