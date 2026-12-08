use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::reserved_message;
use crate::pipeline::parser::{PResult, Parser, Recover};

impl Parser<'_> {
    /// `record Name:` or `record Name implements Target:`, then an indented
    /// body of fields, methods and properties.
    pub(crate) fn record(&mut self) -> Option<Decl> {
        let head = self.bump();
        let start = head.span.start;
        let name = self.decl_name("a record name after `record`")?;
        let mut decl = Self::empty_decl(DeclHead::Record, head.span, name);
        if self.record_header(&mut decl).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(start);
        Some(decl)
    }

    pub(crate) fn record_header(&mut self, decl: &mut Decl) -> PResult<()> {
        if self.at(&T::LBracket) {
            self.type_params(decl)?;
        }
        if self.at(&T::LParen) {
            if matches!(self.peek_nth(1), T::Name(_)) && self.peek_nth(2) == &T::Colon {
                return Err(self.error_here(
                    "a record's fields go in its body, one per line, as in `id: str`",
                ));
            }
            if !decl.type_params.is_empty() {
                return Err(self.error_here("a generic record can't wrap a value yet"));
            }
            let open = self.bump();
            // Even when the type is broken, this is a record that wraps a
            // value, not one with fields.
            decl.value = Some(TypeExpr {
                kind: TypeExprKind::Error,
                span: open.span,
            });
            decl.value = Some(self.type_expr()?);
            if self.at(&T::Comma) {
                return Err(self.error_here(
                    "a record wraps exactly one value, as in `record InvoiceId(str)`; declare fields in its body, one per line",
                ));
            }
            self.expect(&T::RParen, "`)` after the wrapped type")?;
        }
        if matches!(self.peek(), T::Name(w) if w == "implements") {
            let word = self.bump();
            let target = self.type_expr()?;
            let mut more = Vec::new();
            while self.eat(&T::Comma) {
                more.push(self.type_expr()?);
            }
            let last = more.last().map_or(target.span, |t| t.span);
            decl.relation = Some(Relation {
                span: word.span.to(last),
                word: Ident {
                    name: "implements".into(),
                    span: word.span,
                },
                target,
                more,
            });
        }
        // `record InvoiceId(str)`: no body.
        if decl.value.is_some() && !self.at(&T::Colon) {
            let body_next = self.at(&T::Newline) && self.peek_nth(1) == &T::Indent;
            if !body_next {
                return self.line_end();
            }
        }
        self.colon_or_missing("after the record header")?;
        if !self.at(&T::Newline) {
            return Err(self.error_here("the body of a record must start on a new, indented line"));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            let message = if decl.value.is_some() {
                "expected an indented record body of methods and properties (or no `:`)"
            } else {
                "expected an indented record body with at least one field"
            };
            self.error_at(span, message);
            // Nothing to skip: what follows is the next declaration.
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        if let (T::DocStr(text), T::Newline) = (self.peek().clone(), self.peek_nth(1)) {
            let span = self.bump().span;
            decl.doc = Some(DocString { text, span });
            self.bump();
        }
        let mut members = Vec::new();
        let nested = self.nested(|p| {
            p.members_until_dedent(&mut members);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        if let Some(base) = &decl.value {
            let base = &self.src[base.span.start..base.span.end];
            for m in &members {
                if let Member::Field(f) = m {
                    self.diags.push(
                        Diagnostic::error(
                            f.span,
                            format!("`{}` wraps one `{base}`, so it can't declare fields", decl.name.name),
                        )
                        .with_note("the wrapped value is `.value`; for more fields, declare a record with its fields in the body"),
                    );
                }
            }
            members.retain(|m| !matches!(m, Member::Field(_)));
        }
        if let (Some(doc), None, true) = (&decl.doc, &decl.value, members.is_empty()) {
            self.error_at(
                doc.span,
                "expected an indented record body with at least one field",
            );
        }
        decl.members = members;
        Ok(())
    }

    /// Record members until the `Dedent` closing the body, which is consumed.
    pub(crate) fn members_until_dedent(&mut self, members: &mut Vec<Member>) {
        loop {
            match self.peek().clone() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.members_until_dedent(members);
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::LBrace if !self.quotes.is_empty() => {
                    if self.after_hole() == Some(&T::Colon) {
                        if let Some(f) = self.field() {
                            members.push(Member::Field(f));
                        }
                    } else if let Some(d) = self.hole_decl() {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(w) if w == "property" && self.named_next() => {
                    if let Some(d) = self.def(DeclHead::Property, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(w)
                    if w == "private"
                        && (self.peek_nth(1) == &T::Def
                            || matches!(self.peek_nth(1), T::Name(p) if p == "property")
                                && matches!(self.peek_nth(2), T::Name(_))) =>
                {
                    let kw = self.bump().span;
                    let head = if self.peek() == &T::Def {
                        DeclHead::Def
                    } else {
                        DeclHead::Property
                    };
                    if let Some(mut d) = self.def(head, true) {
                        d.private = Some(kw);
                        d.span = kw.to(d.span);
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(w)
                    if w == "private"
                        && matches!(self.peek_nth(1), T::Name(_))
                        && self.peek_nth(2) == &T::Colon =>
                {
                    let kw = self.bump().span;
                    if let Some(mut f) = self.field() {
                        f.private = Some(kw);
                        f.span = kw.to(f.span);
                        members.push(Member::Field(f));
                    }
                }
                T::Name(_) if self.peek_nth(1) == &T::Colon => {
                    if let Some(f) = self.field() {
                        members.push(Member::Field(f));
                    }
                }
                T::Name(n) if self.peek_nth(1) == &T::Assign => {
                    let span = self.span();
                    self.error_at(
                        span,
                        format!("a field needs a type, as in `{n}: int = ...`"),
                    );
                    self.skip_stmt();
                }
                T::DocStr(_) => {
                    let span = self.span();
                    self.error_at(
                        span,
                        "a docstring goes on the first line of a record body or indented under a field",
                    );
                    self.skip_stmt();
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_stmt();
                }
                _ => {
                    let _ = self.error_here(
                        "expected a field (`name: type`), a method (`def`) or a `property` in the record body",
                    );
                    self.skip_stmt();
                }
            }
        }
    }

    /// A docstring indented under a field: INDENT DocStr NEWLINE DEDENT.
    fn field_doc(&mut self) -> Option<DocString> {
        let T::DocStr(text) = self.peek_nth(1).clone() else {
            return None;
        };
        if self.peek() != &T::Indent
            || self.peek_nth(2) != &T::Newline
            || self.peek_nth(3) != &T::Dedent
        {
            return None;
        }
        self.bump();
        let span = self.bump().span;
        self.bump();
        self.bump();
        Some(DocString { text, span })
    }

    /// `name: Type` or `name: Type = default`, through the end of the line.
    pub(crate) fn field(&mut self) -> Option<Field> {
        let name = self.decl_name("a field name")?;
        self.bump(); // `:`
        let ty = match self.type_expr() {
            Ok(ty) => ty,
            Err(Recover) => {
                self.skip_stmt();
                return Some(Field {
                    private: None,
                    span: self.since(name.span.start),
                    ty: TypeExpr {
                        kind: TypeExprKind::Error,
                        span: name.span,
                    },
                    name,
                    default: None,
                    doc: None,
                });
            }
        };
        let mut default = None;
        if self.eat(&T::Assign) {
            let at = self.span().start;
            match self.expr() {
                Ok(e) => default = Some(e),
                Err(Recover) => {
                    self.skip_stmt();
                    return Some(Field {
                        private: None,
                        span: self.since(name.span.start),
                        name,
                        ty,
                        default: Some(self.error_expr(at)),
                        doc: None,
                    });
                }
            }
        }
        let span = self.since(name.span.start);
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        let doc = self.field_doc();
        Some(Field {
            private: None,
            name,
            ty,
            default,
            doc,
            span,
        })
    }
}
