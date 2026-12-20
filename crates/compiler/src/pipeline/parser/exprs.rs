use super::*;

impl Parser<'_> {
    // ----- expressions --------------------------------------------------

    pub(crate) fn expr(&mut self) -> PResult<Node> {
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
        Ok(v::Cond::new(span, then, cond, otherwise))
    }

    pub(crate) fn postfix(&mut self) -> PResult<Node> {
        let mut e = self.atom()?;
        loop {
            match self.peek() {
                T::LParen => {
                    self.bump();
                    let args = self.nested(|p| p.call_args())?;
                    let span = self.since(e.span.start);
                    e = v::Call::new(span, e, args);
                }
                T::Dot => {
                    self.bump();
                    let name = if self.at(&T::LBrace) && !self.quotes.is_empty() {
                        let (i, span) = self.hole()?;
                        Node::leaf(Kind::Name, &format!("{{{i}}}"), span)
                    } else {
                        let T::Name(n) = self.peek().clone() else {
                            return Err(self.expected("a field name after `.`"));
                        };
                        let t = self.bump();
                        Node::leaf(Kind::Name, &n, t.span)
                    };
                    let span = self.since(e.span.start);
                    e = v::Attr::new(span, e, name);
                }
                T::LBracket => {
                    self.bump();
                    let start = e.span.start;
                    let lo = if self.at(&T::Colon) {
                        None
                    } else {
                        Some(self.nested(|p| p.expr())?)
                    };
                    let hi = if self.eat(&T::Colon) {
                        Some(if self.at(&T::RBracket) {
                            None
                        } else {
                            Some(self.nested(|p| p.expr())?)
                        })
                    } else {
                        None
                    };
                    self.expect(&T::RBracket, "`]`")?;
                    let span = self.since(start);
                    e = match hi {
                        Some(hi) => v::Slice::new(span, e, lo, hi),
                        None => v::Index::new(
                            span,
                            e,
                            lo.expect("an index follows `[` unless a `:` does"),
                        ),
                    };
                }
                _ => return Ok(e),
            }
        }
    }

    pub(super) fn atom(&mut self) -> PResult<Node> {
        let span = self.span();
        let (kind, text) = match self.peek().clone() {
            T::Int(n) => (Kind::Int, n.to_string()),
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
                (Kind::ErrorExpr, String::new())
            }
            T::Float(x) => (Kind::Float, format!("{x:?}")),
            T::Str(s) => (Kind::Str, s),
            T::True => (Kind::Bool, "True".into()),
            T::False => (Kind::Bool, "False".into()),
            T::None => (Kind::NoneLit, String::new()),
            T::Name(n) if n == "quote" && self.at_quote() => {
                return self.quote();
            }
            T::Name(n) => (Kind::Name, n),
            T::FStr(pieces) => {
                self.bump();
                return Ok(v::Fstr::new(span, self.fstring(&pieces)));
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
            T::Error => (Kind::ErrorExpr, String::new()),
            T::Reserved(w) => {
                self.error_at(span, reserved_message(w));
                return Err(Recover);
            }
            T::LBrace if !self.quotes.is_empty() => {
                let (i, span) = self.hole()?;
                return Ok(Node::leaf(Kind::Hole, &i.to_string(), span));
            }
            T::LBrace => {
                self.bump();
                return self.nested(|p| p.dict_or_comprehension(span.start));
            }
            _ => return Err(self.expected("an expression")),
        };
        self.bump();
        Ok(Node::leaf(kind, &text, span))
    }
}
