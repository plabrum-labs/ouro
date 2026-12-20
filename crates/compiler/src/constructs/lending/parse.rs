use crate::driver::span::Span;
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
    pub(crate) fn yield_stmt(&mut self, target: Option<Node>) -> Node {
        let yield_span = self.bump().span;
        let at = self.span().start;
        if self.at_line_end() {
            self.error_here("`yield` needs a value, as in `yield conn`");
            self.skip_stmt();
            return self.stmt_error();
        }
        let kw = Some(Node::leaf(Kind::Keyword, "yield", yield_span));
        match self.expr() {
            Ok(value) => {
                let y = v::Yield::new(yield_span, kw, target, value);
                self.line_end_or_skip(y)
            }
            Err(Recover) => {
                self.skip_stmt();
                v::Yield::new(yield_span, kw, target, self.error_expr(at))
            }
        }
    }

    /// `with call as name:` and its block.
    pub(crate) fn with_stmt(&mut self) -> Node {
        let with_span = self.bump().span;
        let call = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                return self.stmt_error();
            }
        };
        if !self.at(&T::Reserved("as")) {
            let _ = self.expected("`as` and a name after the `with` call, as in `with f(x) as v:`");
            self.skip_stmt();
            return self.stmt_error();
        }
        self.bump();
        let name = match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                if n == "_" {
                    Node::leaf(Kind::Discard, "", t.span)
                } else {
                    Node::leaf(Kind::Name, &n, t.span)
                }
            }
            _ => {
                let _ = self.expected("a name after `as`");
                self.skip_stmt();
                return self.stmt_error();
            }
        };
        if self.colon_or_missing("after the `with` header").is_err() {
            self.skip_stmt();
            return self.stmt_error();
        }
        let body = self.block("after the `with` header");
        let kw = Some(Node::leaf(Kind::Keyword, "with", with_span));
        v::With::new(with_span, kw, call, name, body)
    }
}
