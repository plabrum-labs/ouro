use super::*;

impl Parser<'_> {
    // ----- expressions --------------------------------------------------

    pub(crate) fn expr(&mut self) -> PResult<Expr> {
        if self.at(&T::Fn) {
            return self.nested(|p| p.lambda());
        }
        let then = self.or_expr()?;
        if !self.at(&T::If) {
            return Ok(then);
        }
        self.bump();
        let cond = self.or_expr()?;
        if !self.eat(&T::Else) {
            return Err(
                self.expected("`else` in the conditional expression `a if condition else b`")
            );
        }
        let otherwise = self.nested(|p| p.expr())?;
        let span = then.span.to(otherwise.span);
        Ok(Expr {
            kind: ExprKind::Cond {
                then: Box::new(then),
                cond: Box::new(cond),
                otherwise: Box::new(otherwise),
            },
            span,
        })
    }

    pub(crate) fn postfix(&mut self) -> PResult<Expr> {
        let mut e = self.atom()?;
        loop {
            match self.peek() {
                T::LParen => {
                    self.bump();
                    let args = self.nested(|p| p.call_args())?;
                    let span = self.since(e.span.start);
                    e = Expr {
                        kind: ExprKind::Call {
                            func: Box::new(e),
                            args,
                        },
                        span,
                    };
                }
                T::Dot => {
                    self.bump();
                    let name = if self.at(&T::LBrace) && !self.quotes.is_empty() {
                        let (i, span) = self.hole()?;
                        Ident {
                            name: format!("{{{i}}}"),
                            span,
                        }
                    } else {
                        let T::Name(n) = self.peek().clone() else {
                            return Err(self.expected("a field name after `.`"));
                        };
                        let t = self.bump();
                        Ident {
                            name: n,
                            span: t.span,
                        }
                    };
                    let span = self.since(e.span.start);
                    e = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(e),
                            name,
                        },
                        span,
                    };
                }
                T::LBracket => {
                    self.bump();
                    let start = e.span.start;
                    let lo = if self.at(&T::Colon) {
                        None
                    } else {
                        Some(Box::new(self.nested(|p| p.expr())?))
                    };
                    let kind = if self.eat(&T::Colon) {
                        let hi = if self.at(&T::RBracket) {
                            None
                        } else {
                            Some(Box::new(self.nested(|p| p.expr())?))
                        };
                        ExprKind::Slice {
                            base: Box::new(e),
                            lo,
                            hi,
                        }
                    } else {
                        ExprKind::Index {
                            base: Box::new(e),
                            index: lo.expect("an index follows `[` unless a `:` does"),
                        }
                    };
                    self.expect(&T::RBracket, "`]`")?;
                    let span = self.since(start);
                    e = Expr { kind, span };
                }
                _ => return Ok(e),
            }
        }
    }

    pub(super) fn atom(&mut self) -> PResult<Expr> {
        let span = self.span();
        let kind = match self.peek().clone() {
            T::Int(v) => ExprKind::Int(v),
            T::IntMinMagnitude => {
                if !self.line_has_lexer_error() {
                    self.diags.push(
                        Diagnostic::error(span, lexer::INT_TOO_LARGE)
                            .with_note(lexer::int_too_large_note()),
                    );
                }
                // From here on the token counts as already reported.
                let here = self.pos.min(self.tokens.len() - 1);
                self.tokens[here].kind = T::Error;
                ExprKind::Error
            }
            T::Float(v) => ExprKind::Float(v),
            T::Str(s) => ExprKind::Str(s),
            T::True => ExprKind::Bool(true),
            T::False => ExprKind::Bool(false),
            T::None => ExprKind::None,
            T::Name(n) if n == "quote" && self.at_quote() => {
                return self.quote();
            }
            T::Name(n) => ExprKind::Name(n),
            T::FStr(pieces) => {
                self.bump();
                return Ok(Expr {
                    kind: ExprKind::FStr(self.fstring(&pieces)),
                    span,
                });
            }
            T::LParen => {
                self.bump();
                return self.nested(|p| p.paren_or_tuple(span.start));
            }
            T::LBracket => {
                self.bump();
                return self.nested(|p| p.list_or_comprehension(span.start));
            }
            T::Fn => {
                self.error_at(
                    span,
                    "a lambda can't be an operand here; put it in parentheses: `(fn(x) => ...)`",
                );
                return Err(Recover);
            }
            T::DocStr(_) => {
                self.bump();
                self.error_at(
                    span,
                    "triple-quoted strings are only docstrings; use `join([...], \"\\n\")` for multi-line text",
                );
                return Err(Recover);
            }
            T::Error if span.is_empty() => return Err(Recover),
            T::Error => ExprKind::Error,
            T::Reserved(w) => {
                self.error_at(span, reserved_message(w));
                return Err(Recover);
            }
            T::LBrace if !self.quotes.is_empty() => {
                let (i, span) = self.hole()?;
                return Ok(Expr {
                    kind: ExprKind::Hole(i),
                    span,
                });
            }
            T::LBrace => {
                // Skip the whole literal so nothing cascades after it.
                let mut depth = 0usize;
                loop {
                    match self.peek() {
                        T::LBrace => depth += 1,
                        T::RBrace => depth = depth.saturating_sub(1),
                        T::Eof => break,
                        _ => {}
                    }
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                if !self.line_has_lexer_error() && !self.in_unclosed(span.start) {
                    self.diags.push(
                        Diagnostic::error(span, "Ouro has no dict or set literals")
                            .with_note("use a list of records or tuples"),
                    );
                }
                return Err(Recover);
            }
            _ => return Err(self.expected("an expression")),
        };
        self.bump();
        Ok(Expr { kind, span })
    }
}
