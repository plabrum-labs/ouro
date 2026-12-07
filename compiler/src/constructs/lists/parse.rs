use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// A comprehension's `for` with a tuple pattern.
    pub(crate) fn tuple_target_error(&mut self) {
        let _ = self.error_here("a comprehension's `for` binds one name");
        if let Some(d) = self.diags.pop() {
            self.diags.push(
                d.with_note(
                    "to take a tuple apart, write a helper that does `match t:` with `case (a, b):`",
                )
                .with_note("then call it from the comprehension: `[area(t) for t in pairs]`"),
            );
        }
    }

    /// After `(`: a parenthesized expression or a tuple, through the `)`.
    pub(crate) fn paren_or_tuple(&mut self, start: usize) -> PResult<Expr> {
        if self.at(&T::RParen) {
            let _ = self.error_here(
                "an empty tuple `()` isn't supported; a tuple has at least two elements",
            );
            return Err(Recover);
        }
        let first = self.expr()?;
        if !self.at(&T::Comma) {
            self.expect(&T::RParen, "`)`")?;
            return Ok(Expr {
                kind: ExprKind::Paren(Box::new(first)),
                span: self.since(start),
            });
        }
        let mut items = vec![first];
        while self.eat(&T::Comma) {
            if self.at(&T::RParen) {
                break;
            }
            items.push(self.expr()?);
        }
        if items.len() == 1 {
            let _ = self.error_here(
                "a tuple has at least two elements; for a single value, leave out the `,`",
            );
            return Err(Recover);
        }
        if !self.at(&T::RParen) {
            return Err(self.expected("`,` or `)` in the tuple"));
        }
        self.bump();
        Ok(Expr {
            kind: ExprKind::Tuple(items),
            span: self.since(start),
        })
    }

    /// After `[`: a list literal or a comprehension, through the `]`.
    pub(crate) fn list_or_comprehension(&mut self, start: usize) -> PResult<Expr> {
        let mut items = Vec::new();
        while !self.at(&T::RBracket) {
            let item = if self.at(&T::Star) {
                let star = self.span().start;
                self.bump();
                let inner = self.expr()?;
                Expr {
                    kind: ExprKind::Spread(Box::new(inner)),
                    span: self.since(star),
                }
            } else {
                self.expr()?
            };
            if items.is_empty() && self.at(&T::For) {
                return self.comprehension(start, item);
            }
            items.push(item);
            if !self.eat(&T::Comma) && !self.at(&T::RBracket) {
                return Err(self.expected("`,` or `]` in the list"));
            }
        }
        self.bump();
        Ok(Expr {
            kind: ExprKind::List(items),
            span: self.since(start),
        })
    }

    /// The clauses of a comprehension after its element, through the `]`.
    /// An iterable or condition is an `or` expression, as in Python, so
    /// `[x for x in xs if p(x)]` doesn't read `xs if ...` as a conditional.
    pub(crate) fn comprehension(&mut self, start: usize, elem: Expr) -> PResult<Expr> {
        let mut clauses = Vec::new();
        loop {
            let clause_start = self.span().start;
            match self.peek().clone() {
                T::For => {
                    self.bump();
                    let target = match self.peek().clone() {
                        T::Name(n) => {
                            let t = self.bump();
                            if matches!(self.peek(), T::Comma) {
                                self.tuple_target_error();
                                return Err(Recover);
                            }
                            if n == "_" {
                                CompTarget::Discard(t.span)
                            } else {
                                CompTarget::Name(Ident {
                                    name: n,
                                    span: t.span,
                                })
                            }
                        }
                        T::LParen => {
                            self.tuple_target_error();
                            return Err(Recover);
                        }
                        _ => return Err(self.expected("a name after `for`")),
                    };
                    self.expect(&T::In, "`in`")?;
                    let iter = self.or_expr()?;
                    clauses.push(CompClause::For {
                        target,
                        span: self.since(clause_start),
                        iter,
                    });
                }
                T::If => {
                    self.bump();
                    let cond = self.or_expr()?;
                    clauses.push(CompClause::If {
                        span: self.since(clause_start),
                        cond,
                    });
                }
                T::RBracket => {
                    self.bump();
                    return Ok(Expr {
                        kind: ExprKind::Comprehension {
                            elem: Box::new(elem),
                            clauses,
                        },
                        span: self.since(start),
                    });
                }
                _ => return Err(self.expected("`for`, `if`, or `]` in the comprehension")),
            }
        }
    }
}
