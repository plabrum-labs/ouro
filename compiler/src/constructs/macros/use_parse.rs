use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{PResult, Parser};

impl Parser<'_> {
    /// A top-level macro use: `word a.b [on x] [(params)] [-> T raises E]
    /// [: block]`. The current token is the head word, followed by a name.
    pub(crate) fn form_decl(&mut self) -> Option<Decl> {
        let head_tok = self.bump();
        let start = head_tok.span.start;
        let T::Name(word) = head_tok.kind.clone() else {
            return None;
        };
        let word = Ident {
            name: word,
            span: head_tok.span,
        };
        let first = self.decl_name("a name after the macro's name")?;
        let mut parts = vec![first];
        while self.at(&T::Dot) {
            self.bump();
            let Some(part) = self.decl_name("a name after `.`") else {
                self.skip_to_top_level();
                return None;
            };
            parts.push(part);
        }
        let path = ModPath {
            span: parts[0].span.to(parts[parts.len() - 1].span),
            parts,
        };
        let name = Ident {
            name: path.dotted(),
            span: path.span,
        };
        let mut decl = Self::empty_decl(DeclHead::Form, head_tok.span, name);
        decl.params = Some(Vec::new());
        decl.form = Some(FormHead { word, path });
        let header = if matches!(self.peek(), T::Name(w) if w == "on") {
            self.bump();
            self.on_target().map(|e| decl.on = Some(e))
        } else {
            Ok(())
        };
        if header.and_then(|()| self.use_header(&mut decl)).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(start);
        Some(decl)
    }

    fn use_header(&mut self, decl: &mut Decl) -> PResult<()> {
        if self.eat(&T::LParen) {
            self.use_params(decl)?;
        }
        if self.eat(&T::Arrow) {
            decl.ret = Some(self.type_expr()?);
            decl.lends = self.lends_kw();
            if self.at(&T::Raises) {
                decl.raises = Some(self.raises_clause()?);
            }
        }
        let context = "after the macro use";
        if self.at(&T::Colon) || (self.at(&T::Newline) && self.peek_nth(1) == &T::Indent) {
            if self.colon_or_missing(context)? {
                if self.at_fields_block() {
                    self.fields_block(decl);
                } else {
                    self.use_block(decl, context);
                }
            }
        } else if !matches!(self.peek(), T::Newline | T::Eof | T::Dedent) {
            return Err(self.expected("`:` or the end of the line after the macro use"));
        }
        Ok(())
    }

    fn use_params(&mut self, decl: &mut Decl) -> PResult<()> {
        let mut params = Vec::new();
        while !self.at(&T::RParen) {
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a parameter name"));
            };
            let name_tok = self.bump();
            let name = Ident {
                name: n,
                span: name_tok.span,
            };
            let mut ty = None;
            let mut default = None;
            if self.eat(&T::Colon) {
                ty = Some(self.type_expr()?);
            } else if self.eat(&T::Assign) {
                default = Some(self.expr()?);
            }
            params.push(Param {
                span: self.since(name.span.start),
                name,
                ty,
                default,
            });
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the parameter list"));
            }
        }
        self.bump();
        decl.params = Some(params);
        Ok(())
    }

    /// The block's first line is `name: T` with no value: a field, as in a
    /// record body, so the block is fields and methods.
    fn at_fields_block(&self) -> bool {
        if !(self.at(&T::Newline) && self.peek_nth(1) == &T::Indent) {
            return false;
        }
        if !(matches!(self.peek_nth(2), T::Name(_)) && self.peek_nth(3) == &T::Colon) {
            return false;
        }
        let mut i = 4;
        loop {
            match self.peek_nth(i) {
                T::Newline | T::Eof => return true,
                T::Assign => return false,
                _ => i += 1,
            }
        }
    }

    fn fields_block(&mut self, decl: &mut Decl) {
        self.bump();
        self.bump();
        let mut members = Vec::new();
        if self
            .nested(|p| {
                p.members_until_dedent(&mut members);
                Ok(())
            })
            .is_err()
        {
            self.skip_rest_of_block();
        }
        decl.members = members;
    }
}
