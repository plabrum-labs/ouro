use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// The contextual `lends` after a result type.
    pub(crate) fn lends_kw(&mut self) -> Option<Span> {
        if matches!(self.peek(), T::Name(n) if n == "lends") {
            Some(self.bump().span)
        } else {
            None
        }
    }

    /// `yield e`, with the `yield` as the current token. `target` is the
    /// `name =` or `_ =` that came before it.
    pub(crate) fn yield_stmt(&mut self, target: Option<BindTarget>) -> StmtKind {
        let yield_span = self.bump().span;
        let at = self.span().start;
        if self.at_line_end() {
            self.error_here("`yield` needs a value, as in `yield conn`");
            self.skip_stmt();
            return StmtKind::Error;
        }
        match self.expr() {
            Ok(value) => self.line_end_or_skip(StmtKind::Yield {
                target,
                value,
                yield_span,
            }),
            Err(Recover) => {
                self.skip_stmt();
                StmtKind::Yield {
                    target,
                    value: self.error_expr(at),
                    yield_span,
                }
            }
        }
    }

    /// `with call as name:` and its block.
    pub(crate) fn with_stmt(&mut self) -> StmtKind {
        let with_span = self.bump().span;
        let call = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                return StmtKind::Error;
            }
        };
        if !self.at(&T::Reserved("as")) {
            let _ = self.expected("`as` and a name after the `with` call, as in `with f(x) as v:`");
            self.skip_stmt();
            return StmtKind::Error;
        }
        self.bump();
        let name = match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                if n == "_" {
                    BindTarget::Discard(t.span)
                } else {
                    BindTarget::Name(Ident {
                        name: n,
                        span: t.span,
                    })
                }
            }
            _ => {
                let _ = self.expected("a name after `as`");
                self.skip_stmt();
                return StmtKind::Error;
            }
        };
        if self.colon_or_missing("after the `with` header").is_err() {
            self.skip_stmt();
            return StmtKind::Error;
        }
        let body = self.block("after the `with` header");
        StmtKind::With {
            call,
            name,
            body,
            with_span,
        }
    }
}
