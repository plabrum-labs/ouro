use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// A comprehension's `for` with a tuple pattern.
    /// What a comprehension's `for` binds: `x`, `_`, or names in a tuple
    /// (`i, x` or `(i, x)`).
    pub(crate) fn comp_target(&mut self) -> PResult<CompTarget> {
        let start = self.span().start;
        let paren = self.eat(&T::LParen);
        let mut items = vec![self.target_name()?];
        while self.eat(&T::Comma) {
            if paren && self.at(&T::RParen) {
                break;
            }
            items.push(self.target_name()?);
        }
        if paren {
            self.expect(&T::RParen, "`)`")?;
        }
        if items.len() == 1 {
            return Ok(items.remove(0));
        }
        Ok(CompTarget::Tuple(items, self.since(start)))
    }

    fn target_name(&mut self) -> PResult<CompTarget> {
        match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                Ok(if n == "_" {
                    CompTarget::Discard(t.span)
                } else {
                    CompTarget::Name(Ident {
                        name: n,
                        span: t.span,
                    })
                })
            }
            _ => Err(self.expected("a name after `for`")),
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
                return self.comprehension(start, item, &T::RBracket);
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
    pub(crate) fn comprehension(&mut self, start: usize, elem: Expr, close: &T) -> PResult<Expr> {
        let mut clauses = Vec::new();
        loop {
            let clause_start = self.span().start;
            match self.peek().clone() {
                T::For => {
                    self.bump();
                    let target = self.comp_target()?;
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
                t if t == *close => {
                    self.bump();
                    let (elem, dict) = (Box::new(elem), *close == T::RBrace);
                    let kind = if dict {
                        ExprKind::DictComp { elem, clauses }
                    } else {
                        ExprKind::Comprehension { elem, clauses }
                    };
                    return Ok(Expr {
                        kind,
                        span: self.since(start),
                    });
                }
                _ if *close == T::RBrace => {
                    return Err(self.expected("`for`, `if`, or `}` in the comprehension"))
                }
                _ => return Err(self.expected("`for`, `if`, or `]` in the comprehension")),
            }
        }
    }
}
