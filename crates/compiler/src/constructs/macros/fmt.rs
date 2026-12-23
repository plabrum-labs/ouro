use crate::driver::span::Span;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::{blank_lines, column, line_start, Formatter};
use crate::pipeline::tree::ident_hole;
use crate::pipeline::tree::{head_word, kw_span, v, View};

impl Formatter<'_> {
    pub(crate) fn quote(&mut self, q: v::Quote, end: usize) -> Doc {
        self.quote_headed(q, end, "quote:".to_string())
    }

    /// `quote name:` and its block, when the `let` is the statement form.
    pub(crate) fn quote_stmt(&mut self, l: v::Let, end: usize) -> Option<Doc> {
        let v::Expr::Quote(q) = l.value() else {
            return None;
        };
        let block = matches!(q.body(), v::QuoteBody::Stmts(_) | v::QuoteBody::Decls(_));
        let is_stmt = block
            && l.ty().is_none()
            && l.except().is_none()
            && kw_span(q.kw(), q.span()).start < l.target().span().start;
        let name = self.target_text(l.target());
        is_stmt.then(|| self.quote_headed(q, end, format!("quote {name}:")))
    }

    fn quote_headed(&mut self, q: v::Quote, end: usize, header: String) -> Doc {
        self.quote_holes
            .push(q.holes().map(|h| h.node().clone()).collect());
        let doc = match q.body() {
            v::QuoteBody::Expr(e) => Doc::Concat(vec![text("quote: "), self.expr(e, end)]),
            v::QuoteBody::Arg(a) => {
                let name = a.name().map(|n| self.name_text(n));
                let value = self.expr(a.value(), end);
                Doc::Concat(vec![
                    text("quote: "),
                    name.unwrap_or_else(|| text("")),
                    text("="),
                    value,
                ])
            }
            v::QuoteBody::Case(c) => {
                let arm = self.arm(c, end);
                Doc::Concat(vec![text("quote:"), Doc::Indent(vec![Doc::HardLine, arm])])
            }
            v::QuoteBody::Stmts(stmts) => {
                let mut out = vec![text(&header)];
                let stmts: Vec<v::Stmt> = stmts.items().collect();
                let col = self.line_indent(kw_span(q.kw(), q.span()).start);
                self.body_stmts(&stmts, col, end, &mut out);
                Doc::Concat(out)
            }
            v::QuoteBody::Decls(decls) => {
                let mut out = vec![text(&header)];
                let members: Vec<v::Member> = decls.items().collect();
                if let Some(first) = members.first() {
                    self.eol_before(first.span().start, &mut out);
                }
                let mut items = Vec::new();
                let mut first = true;
                for (i, &m) in members.iter().enumerate() {
                    let start = m.span().start;
                    self.leading(start, &mut items, &mut first);
                    if !first && blank_lines(self.src, self.last_end, start) > 0 {
                        items.push(Doc::HardLine);
                    }
                    first = false;
                    items.push(Doc::HardLine);
                    let next = members.get(i + 1).map_or(end, |n| n.span().start);
                    items.push(self.member(m, next));
                }
                out.push(Doc::Indent(items));
                Doc::Concat(out)
            }
        };
        self.quote_holes.pop();
        doc
    }

    fn line_indent(&self, pos: usize) -> usize {
        let start = line_start(self.src, pos);
        let indent = self.src[start..pos].len() - self.src[start..pos].trim_start().len();
        column(self.src, start + indent)
    }

    pub(crate) fn hole(&mut self, i: usize) -> Doc {
        let Some(n) = self.quote_holes.last().and_then(|h| h.get(i)).cloned() else {
            return text(format!("{{{i}}}"));
        };
        let h = v::QuoteHole::of(&n);
        let inner = self.expr(h.expr(), h.span().end);
        self.last_end = self.last_end.max(h.span().end);
        let open = if h.splice().is_some() { "{.." } else { "{" };
        Doc::Concat(vec![text(open), inner, text("}")])
    }

    /// Hole `i` as it was written, or `span`'s source outside its quote.
    pub(crate) fn hole_source(&self, i: usize, span: Span) -> String {
        let Some(n) = self.quote_holes.last().and_then(|h| h.get(i)) else {
            return self.slice(span).to_string();
        };
        let h = v::QuoteHole::of(n);
        let open = if h.splice().is_some() { "{.." } else { "{" };
        format!("{open}{}}}", self.slice(h.expr().span()))
    }

    /// A declared name, or the hole that stands for it in a quote.
    pub(crate) fn name_text(&mut self, name: v::Name) -> Doc {
        match ident_hole(name.text()) {
            Some(i) => self.hole(i),
            None => text(name.text()),
        }
    }

    /// A use's block: its lines and `def`s in source order.
    pub(crate) fn use_body(
        &mut self,
        block: v::Block,
        members: &[v::Member],
        header_col: usize,
        limit: usize,
        out: &mut Vec<Doc>,
    ) {
        enum Line<'a> {
            Stmt(v::Stmt<'a>),
            Def(v::DeclParts<'a>),
        }
        let mut lines: Vec<(usize, Line)> = block
            .stmts()
            .map(|s| (s.span().start, Line::Stmt(s)))
            .collect();
        for m in members {
            match *m {
                v::Member::Decl(d) => lines.push((d.span().start, Line::Def(d.parts()))),
                v::Member::Hole(h) => {
                    lines.push((h.span().start, Line::Def(v::DeclParts(h.node()))))
                }
                _ => {}
            }
        }
        lines.sort_by_key(|(start, _)| *start);
        if let Some((start, _)) = lines.first() {
            self.eol_before(*start, out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, (start, line)) in lines.iter().enumerate() {
            self.leading(*start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, *start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = lines.get(i + 1).map_or(limit, |(n, _)| *n);
            items.push(match line {
                Line::Stmt(s) => self.stmt(*s, next),
                Line::Def(d) => self.decl(*d, next),
            });
        }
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

    /// A top-level macro use and its block, if it has one.
    pub(crate) fn form(&mut self, d: v::DeclParts, limit: usize) -> Doc {
        let members: Vec<v::Member> = d.members().items().collect();
        if d.body().is_none() && !members.is_empty() {
            let mut out = self.form_header_doc(d);
            out.push(text(":"));
            self.members_body(d, limit, &mut out);
            return Doc::Concat(out);
        }
        let mut out = self.form_header_doc(d);
        let Some(body) = d.body() else {
            self.last_end = d.span().end;
            self.stmt_eol(d.span().end, &mut out);
            return Doc::Concat(out);
        };
        out.push(text(":"));
        let mut doc_items = Vec::new();
        if let Some(doc) = d.doc() {
            self.eol_before(doc.span().start, &mut out);
            doc_items.push(Doc::HardLine);
            doc_items.push(self.docstring(doc));
            self.stmt_eol(doc.span().end, &mut doc_items);
        }
        let col = column(self.src, d.span().start);
        if members.is_empty() {
            self.body(body, col, limit, &mut out);
        } else {
            self.use_body(body, &members, col, limit, &mut out);
        }
        if let Some(Doc::Indent(items)) = out.last_mut() {
            items.splice(0..0, doc_items);
        }
        Doc::Concat(out)
    }

    /// The use's macro name, name, settings, return type and `raises`.
    pub(crate) fn form_header_doc(&mut self, d: v::DeclParts) -> Vec<Doc> {
        let word = d.form().map_or(head_word(d.kind()), |f| f.word().text());
        let name = self.name_text(d.name());
        let mut out = vec![text(word), text(" "), name];
        self.last_end = d.name().span().end;
        if let Some(on) = d.on() {
            out.push(text(" on "));
            out.push(self.expr(on, on.span().end));
            self.last_end = on.span().end;
        }
        let params = crate::pipeline::tree::params(d).unwrap_or_default();
        if !params.is_empty() || self.src[self.last_end..].trim_start().starts_with('(') {
            let after_params = params.last().map_or(self.last_end, |p| p.span().end);
            let close = self.find(after_params, d.span().end, ")");
            out.push(self.list(
                "(",
                ")",
                &params,
                close,
                close + 1,
                true,
                |p| p.span(),
                |f, p| f.param(*p),
            ));
        }
        if let Some(ret) = d.ret() {
            out.push(text(" -> "));
            out.push(self.type_expr(ret));
            self.last_end = ret.span().end;
        }
        if let Some(lends) = d.lends() {
            out.push(text(" lends"));
            self.last_end = lends.span().end;
        }
        if let Some(raises) = d.raises() {
            out.push(text(" raises "));
            for (i, t) in raises.types().enumerate() {
                if i > 0 {
                    out.push(text(" | "));
                }
                out.push(self.type_expr(t));
            }
            self.last_end = raises.span().end;
        }
        out
    }

    /// A member of a record body or a quote's declarations.
    pub(crate) fn member(&mut self, m: v::Member, next: usize) -> Doc {
        match m {
            v::Member::Field(f) => self.field(f),
            v::Member::Const(c) => self.constant(c),
            v::Member::Decl(_) | v::Member::Hole(_) => self.decl(v::DeclParts(m.node()), next),
        }
    }
}
