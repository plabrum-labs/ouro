use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{reserved_message, PResult, Parser};

impl Parser<'_> {
    /// `enum Name:` or `enum Name implements Target:`, then an indented
    /// body of variants.
    pub(crate) fn enum_decl(&mut self) -> Option<Decl> {
        let head = self.bump();
        let start = head.span.start;
        let name = self.decl_name("an enum name after `enum`")?;
        let mut decl = Self::empty_decl(DeclHead::Enum, head.span, name);
        if self.enum_header(&mut decl).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(start);
        Some(decl)
    }

    pub(crate) fn enum_header(&mut self, decl: &mut Decl) -> PResult<()> {
        if self.at(&T::LBracket) {
            self.type_params(decl)?;
        }
        if self.at(&T::LParen) {
            return Err(self.error_here("enums with values aren't supported yet"));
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
        self.colon_or_missing("after the enum header")?;
        if !self.at(&T::Newline) {
            return Err(self.error_here("the body of an enum must start on a new, indented line"));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(
                span,
                "expected an indented enum body with at least one case",
            );
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        let mut variants = Vec::new();
        let mut members = Vec::new();
        let nested = self.nested(|p| {
            p.variants_until_dedent(&mut variants, &mut members);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        decl.variants = variants;
        decl.members = members;
        Ok(())
    }

    /// Enum variants until the `Dedent` closing the body, which is consumed.
    pub(crate) fn variants_until_dedent(
        &mut self,
        variants: &mut Vec<Variant>,
        members: &mut Vec<Member>,
    ) {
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
                    self.variants_until_dedent(variants, members);
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(_) => {
                    if let Some(v) = self.variant() {
                        variants.push(v);
                    }
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_stmt();
                }
                _ => {
                    let _ = self.error_here(
                        "expected a case of the enum, such as `Empty` or `Circle(radius: float)`",
                    );
                    self.skip_stmt();
                }
            }
        }
    }

    /// `Name` or `Name(field: Type, ...)`, through the end of the line.
    pub(crate) fn variant(&mut self) -> Option<Variant> {
        let T::Name(n) = self.peek().clone() else {
            unreachable!("variant() is called at a name");
        };
        let t = self.bump();
        let name = Ident {
            name: n,
            span: t.span,
        };
        let mut fields = Vec::new();
        let mut parens = false;
        if self.at(&T::LParen) {
            parens = true;
            self.bump();
            let parsed = (|| -> PResult<()> {
                while !self.at(&T::RParen) {
                    let T::Name(fname) = self.peek().clone() else {
                        return Err(self.expected("a field name"));
                    };
                    let ft = self.bump();
                    let fname = Ident {
                        name: fname,
                        span: ft.span,
                    };
                    if !self.at(&T::Colon) {
                        return Err(self.expected(&format!(
                            "`:` and a type after the field name, as in `{}: int`",
                            fname.name
                        )));
                    }
                    self.bump();
                    let ty = self.type_expr()?;
                    fields.push(Field {
                        private: None,
                        span: fname.span.to(ty.span),
                        name: fname,
                        ty,
                        default: None,
                        doc: None,
                    });
                    if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                        return Err(self.expected("`,` or `)` in the case's fields"));
                    }
                }
                self.bump();
                Ok(())
            })();
            if parsed.is_err() {
                self.skip_stmt();
                return Some(Variant {
                    span: self.since(name.span.start),
                    name,
                    fields,
                    parens,
                    broken: true,
                });
            }
        }
        let span = self.since(name.span.start);
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        Some(Variant {
            name,
            fields,
            parens,
            broken: false,
            span,
        })
    }
}
