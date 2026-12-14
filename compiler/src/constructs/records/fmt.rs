use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;
use crate::pipeline::fmt::{blank_lines, column};
use crate::pipeline::tree::{head_word, relation, v, Kind};

impl Formatter<'_> {
    /// `record Name implements Eq:` and its members, one per line.
    pub(crate) fn record(&mut self, d: v::DeclParts, limit: usize) -> Doc {
        if d.kind() == Kind::Impl {
            return self.impl_decl(d, limit);
        }
        let name = self.name_text(d.name());
        let mut out = vec![text(head_word(d.kind())), text(" "), name];
        out.push(self.type_params(d));
        self.last_end = d.name().span().end;
        if let Some(m) = d.derive() {
            out.push(text(format!("(derive={})", m.text())));
            self.last_end = m.span().end + 1;
        }
        if let (Kind::Record, Some(base)) = (d.kind(), d.value()) {
            out.push(text("("));
            out.push(self.type_expr(base));
            out.push(text(")"));
            self.last_end = base.span().end;
        }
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
        if d.kind() == Kind::Posting {
            let source = d.value().unwrap();
            out.push(text("("));
            out.push(self.type_expr(source));
            out.push(text(")"));
            self.last_end = self.last_end.max(source.span().end);
        }
        // `record InvoiceId(str)`: no body.
        if d.kind() == Kind::Record && d.members().items().len() == 0 && d.doc().is_none() {
            self.last_end = d.span().end;
            self.stmt_eol(d.span().end, &mut out);
            return Doc::Concat(out);
        }
        out.push(text(":"));
        self.members_body(d, limit, &mut out);
        Doc::Concat(out)
    }

    /// `[T, V: C] Field[T, V] implements Gt[V, R]:` and its hooks.
    fn impl_decl(&mut self, d: v::DeclParts, limit: usize) -> Doc {
        let mut out = Vec::new();
        if d.tparams().items().len() > 0 {
            let parts: Vec<String> = d
                .tparams()
                .items()
                .map(|p| match p.bound() {
                    Some(b) => format!("{}: {}", p.name(), self.type_text(b)),
                    None => p.name().to_string(),
                })
                .collect();
            out.push(text(format!("[{}] ", parts.join(", "))));
        }
        let target = d.value().expect("an implementation has a type");
        let contract = relation(d).expect("an implementation has a contract");
        out.push(self.type_expr(target));
        out.push(text(" implements "));
        out.push(self.type_expr(contract.targets().next().unwrap()));
        self.last_end = contract.span().end;
        out.push(text(":"));
        self.members_body(d, limit, &mut out);
        Doc::Concat(out)
    }

    /// The members of a record or model (and a leading docstring), one per
    /// line, indented under the header.
    pub(crate) fn members_body(&mut self, d: v::DeclParts, limit: usize, out: &mut Vec<Doc>) {
        let header_col = column(self.src, d.span().start);
        let members: Vec<v::Member> = d.members().items().collect();
        if let Some(doc) = d.doc() {
            self.eol_before(doc.span().start, out);
        } else if let Some(first) = members.first() {
            self.eol_before(first.span().start, out);
        }
        let mut items = Vec::new();
        let mut first = true;
        if let Some(doc) = d.doc() {
            self.leading(doc.span().start, &mut items, &mut first);
            first = false;
            items.push(Doc::HardLine);
            items.push(self.docstring(doc));
            self.stmt_eol(doc.span().end, &mut items);
        }
        for (i, &m) in members.iter().enumerate() {
            let start = m.span().start;
            // Methods and properties are set off by one blank line, as in
            // Black; between fields, blank lines are kept as written.
            let is_decl = |m: v::Member| matches!(m, v::Member::Decl(_) | v::Member::Hole(_));
            let set_off = i > 0 && (is_decl(m) || is_decl(members[i - 1]));
            let comment_first = self.peek().is_some_and(|c| c.start < start);
            if set_off && comment_first {
                let c = self.peek().unwrap().start;
                if blank_lines(self.src, self.last_end, c) == 0 {
                    items.push(Doc::HardLine);
                }
            }
            self.leading(start, &mut items, &mut first);
            let source_blank = blank_lines(self.src, self.last_end, start) > 0;
            if !first && (source_blank || (set_off && !comment_first)) {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = members.get(i + 1).map_or(limit, |n| n.span().start);
            items.push(self.member(m, next));
        }
        // Own-line comments after the last member, indented deeper than
        // the header, stay at the end of the record.
        while let Some(c) = self.peek() {
            if !c.own_line || c.start >= limit || c.col <= header_col {
                break;
            }
            if blank_lines(self.src, self.last_end, c.start) > 0 {
                items.push(Doc::HardLine);
            }
            items.push(Doc::HardLine);
            let t = self.take();
            items.push(text(t));
        }
        out.push(Doc::Indent(items));
    }

    /// `name: Type` or `name: Type = default`.
    pub(crate) fn field(&mut self, f: v::Field) -> Doc {
        let end = f.span().end;
        let mut out = vec![text(if f.private().is_some() {
            "private "
        } else {
            ""
        })];
        out.push(self.name_text(f.name()));
        out.extend([text(": "), self.type_expr(f.ty())]);
        if let Some(default) = f.default() {
            out.push(text(" = "));
            out.push(self.expr(default, end));
        }
        self.last_end = end;
        self.stmt_eol(end, &mut out);
        if let Some(doc) = f.doc() {
            let mut under = vec![Doc::HardLine, self.docstring(doc)];
            self.stmt_eol(doc.span().end, &mut under);
            out.push(Doc::Indent(under));
        }
        Doc::Concat(out)
    }

    /// A docstring exactly as written, quotes included, and the comment
    /// cursor moved past it.
    pub(crate) fn docstring(&mut self, doc: v::Doc) -> Doc {
        let span = doc.span();
        self.last_end = span.end;
        Doc::Verbatim(self.src[span.start..span.end].to_string())
    }
}
