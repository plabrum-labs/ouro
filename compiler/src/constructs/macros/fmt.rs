use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::{blank_lines, column, line_start, Formatter};

impl Formatter<'_> {
    pub(crate) fn quote(&mut self, q: &Quote, end: usize) -> Doc {
        self.quote_holes.push(q.holes.clone());
        let doc = match &q.body {
            QuoteBody::Expr(e) => Doc::Concat(vec![text("quote: "), self.expr(e, end)]),
            QuoteBody::Arg(a) => {
                let name = a.name.as_ref().map(|n| self.name_text(n));
                let value = self.expr(&a.value, end);
                Doc::Concat(vec![
                    text("quote: "),
                    name.unwrap_or_else(|| text("")),
                    text("="),
                    value,
                ])
            }
            QuoteBody::Arm(arm) => {
                let arm = self.arm(arm, end);
                Doc::Concat(vec![text("quote:"), Doc::Indent(vec![Doc::HardLine, arm])])
            }
            QuoteBody::Stmts(stmts) => {
                let mut out = vec![text("quote:")];
                let block = Block {
                    stmts: stmts.clone(),
                    span: Span::new(q.kw_span.file, q.kw_span.start, end),
                };
                let col = self.line_indent(q.kw_span.start);
                self.body(&block, col, end, &mut out);
                Doc::Concat(out)
            }
            QuoteBody::Decls(members) => {
                let mut out = vec![text("quote:")];
                if let Some(first) = members.first() {
                    self.eol_before(first.span().start, &mut out);
                }
                let mut items = Vec::new();
                let mut first = true;
                for (i, m) in members.iter().enumerate() {
                    let start = m.span().start;
                    self.leading(start, &mut items, &mut first);
                    if !first && blank_lines(self.src, self.last_end, start) > 0 {
                        items.push(Doc::HardLine);
                    }
                    first = false;
                    items.push(Doc::HardLine);
                    let next = members.get(i + 1).map_or(end, |n| n.span().start);
                    items.push(match m {
                        Member::Field(f) => self.field(f),
                        Member::Decl(d) => self.decl(d, next),
                        Member::Const(c) => self.constant(c),
                    });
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
        let Some(h) = self.quote_holes.last().and_then(|h| h.get(i)).cloned() else {
            return text(format!("{{{i}}}"));
        };
        let inner = self.expr(&h.expr, h.span.end);
        self.last_end = self.last_end.max(h.span.end);
        let open = if h.splice { "{.." } else { "{" };
        Doc::Concat(vec![text(open), inner, text("}")])
    }

    /// A declared name, or the hole that stands for it in a quote.
    pub(crate) fn name_text(&mut self, name: &Ident) -> Doc {
        match ident_hole(&name.name) {
            Some(i) => self.hole(i),
            None => text(&name.name),
        }
    }

    /// A use's block: its lines and `def`s in source order.
    pub(crate) fn use_body(
        &mut self,
        block: &Block,
        members: &[Member],
        header_col: usize,
        limit: usize,
        out: &mut Vec<Doc>,
    ) {
        enum Line<'a> {
            Stmt(&'a Stmt),
            Def(&'a Decl),
        }
        let mut lines: Vec<(usize, Line)> = block
            .stmts
            .iter()
            .map(|s| (s.span.start, Line::Stmt(s)))
            .collect();
        for m in members {
            if let Member::Decl(d) = m {
                lines.push((d.span.start, Line::Def(d)));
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
                Line::Stmt(s) => self.stmt(s, next),
                Line::Def(d) => self.decl(d, next),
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
    pub(crate) fn form(&mut self, d: &Decl, limit: usize) -> Doc {
        if d.body.is_none() && !d.members.is_empty() {
            let mut out = self.form_header_doc(d);
            out.push(text(":"));
            self.members_body(d, limit, &mut out);
            return Doc::Concat(out);
        }
        let mut out = self.form_header_doc(d);
        let Some(body) = d.body.as_ref() else {
            self.last_end = d.span.end;
            self.stmt_eol(d.span.end, &mut out);
            return Doc::Concat(out);
        };
        out.push(text(":"));
        let mut doc_items = Vec::new();
        if let Some(doc) = &d.doc {
            self.eol_before(doc.span.start, &mut out);
            doc_items.push(Doc::HardLine);
            doc_items.push(self.docstring(doc));
            self.stmt_eol(doc.span.end, &mut doc_items);
        }
        let col = column(self.src, d.span.start);
        if d.members.is_empty() {
            self.body(body, col, limit, &mut out);
        } else {
            self.use_body(body, &d.members, col, limit, &mut out);
        }
        if let Some(Doc::Indent(items)) = out.last_mut() {
            items.splice(0..0, doc_items);
        }
        Doc::Concat(out)
    }

    /// The use's macro name, name, settings, return type and `raises`.
    pub(crate) fn form_header_doc(&mut self, d: &Decl) -> Vec<Doc> {
        let word = d
            .form
            .as_ref()
            .map_or(d.head.as_str(), |f| f.word.name.as_str());
        let name = self.name_text(&d.name);
        let mut out = vec![text(word), text(" "), name];
        self.last_end = d.name.span.end;
        if let Some(on) = &d.on {
            out.push(text(" on "));
            out.push(self.expr(on, on.span.end));
            self.last_end = on.span.end;
        }
        let params = d.params.as_deref().unwrap_or(&[]);
        if !params.is_empty() || self.src[self.last_end..].trim_start().starts_with('(') {
            let after_params = params.last().map_or(self.last_end, |p| p.span.end);
            let close = self.find(after_params, d.span.end, ")");
            out.push(self.list(
                "(",
                ")",
                params,
                close,
                close + 1,
                true,
                |p| p.span,
                |f, p| f.param(p),
            ));
        }
        if let Some(ret) = &d.ret {
            out.push(text(" -> "));
            out.push(self.type_expr(ret));
            self.last_end = ret.span.end;
        }
        if let Some(lends) = d.lends {
            out.push(text(" lends"));
            self.last_end = lends.end;
        }
        if let Some(raises) = &d.raises {
            out.push(text(" raises "));
            for (i, t) in raises.types.iter().enumerate() {
                if i > 0 {
                    out.push(text(" | "));
                }
                out.push(self.type_expr(t));
            }
            self.last_end = raises.span.end;
        }
        out
    }
}
