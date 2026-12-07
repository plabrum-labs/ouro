use crate::pipeline::ast::*;
use crate::pipeline::fmt::column;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;

impl Formatter<'_> {
    /// `action posts.delete(post, available=...) -> None:` and its body, if
    /// it has one.
    pub(crate) fn form(&mut self, d: &Decl, limit: usize) -> Doc {
        if d.form
            .as_ref()
            .is_some_and(|f| f.word.name == crate::constructs::orm::MODEL_WORD)
        {
            return self.model(d, limit);
        }
        let mut out = self.form_header_doc(d);
        let Some(body) = d.body.as_ref() else {
            self.last_end = d.span.end;
            self.stmt_eol(d.span.end, &mut out);
            return Doc::Concat(out);
        };
        out.push(text(":"));
        // A `dependency` body may start with a docstring.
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

    /// The form's head word, name, settings, return type and `raises`.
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
