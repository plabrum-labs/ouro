use super::*;

impl Parser<'_> {
    // ----- types --------------------------------------------------------

    pub(crate) fn type_expr(&mut self) -> PResult<TypeExpr> {
        let first = self.type_atom()?;
        if !self.at(&T::Pipe) {
            return Ok(first);
        }
        let start = first.span.start;
        let mut parts = vec![first];
        while self.eat(&T::Pipe) {
            parts.push(self.type_atom()?);
        }
        Ok(TypeExpr {
            kind: TypeExprKind::Union(parts),
            span: self.since(start),
        })
    }

    /// The type arguments after an opening `[`, through the closing `]`.
    pub(crate) fn type_arg_list(&mut self) -> PResult<Vec<TypeExpr>> {
        let mut args = Vec::new();
        loop {
            args.push(self.type_expr()?);
            if !self.eat(&T::Comma) {
                break;
            }
            if self.at(&T::RBracket) {
                break;
            }
        }
        self.expect(&T::RBracket, "`]` after the type arguments")?;
        Ok(args)
    }

    pub(super) fn type_atom(&mut self) -> PResult<TypeExpr> {
        match self.peek().clone() {
            T::None => {
                let t = self.bump();
                Ok(TypeExpr {
                    kind: TypeExprKind::None,
                    span: t.span,
                })
            }
            T::Name(n) if n == "rust" && matches!(self.peek_nth(1), T::Dot) => {
                self.rust_type_atom()
            }
            T::Name(n) => {
                let t = self.bump();
                let name = Ident {
                    name: n,
                    span: t.span,
                };
                let mut args = Vec::new();
                if self.eat(&T::LBracket) {
                    args = self.type_arg_list()?;
                }
                Ok(TypeExpr {
                    kind: TypeExprKind::Name { name, args },
                    span: self.since(t.span.start),
                })
            }
            T::LBrace if !self.quotes.is_empty() => {
                let (i, span) = self.hole()?;
                Ok(TypeExpr {
                    kind: TypeExprKind::Hole(i),
                    span,
                })
            }
            T::Fn => self.nested(|p| p.fn_type()),
            T::LParen => {
                let open = self.bump();
                let inner = self.nested(|p| p.type_expr())?;
                self.expect(&T::RParen, "`)` after the parenthesized type")?;
                Ok(TypeExpr {
                    kind: TypeExprKind::Paren(Box::new(inner)),
                    span: self.since(open.span.start),
                })
            }
            _ => Err(self.expected("a type")),
        }
    }

    /// With the current token a `->` after a lambda's parameters: whether a
    /// `=>` follows on this expression's level (so a return type is there).
    pub(crate) fn fat_arrow_follows(&self) -> bool {
        let mut depth = 0usize;
        let mut i = self.pos + 1;
        while let Some(t) = self.tokens.get(i) {
            match &t.kind {
                T::FatArrow if depth == 0 => return true,
                T::LParen | T::LBracket | T::LBrace => depth += 1,
                T::RParen | T::RBracket | T::RBrace => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                T::Comma if depth == 0 => return false,
                T::Newline | T::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }
}
