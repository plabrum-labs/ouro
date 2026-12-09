use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// After `{`: a dict literal or a dict comprehension, through the `}`.
    pub(crate) fn dict_or_comprehension(&mut self, start: usize) -> PResult<Expr> {
        let mut items = Vec::new();
        while !self.at(&T::RBrace) {
            let item_start = self.span().start;
            let key = self.expr()?;
            if !self.at(&T::Colon) {
                return Err(self.expected("`:` after the key (Ouro has no set literals)"));
            }
            self.bump();
            let value = self.expr()?;
            let pair = Expr {
                kind: ExprKind::Tuple(vec![key, value]),
                span: self.since(item_start),
            };
            if items.is_empty() && self.at(&T::For) {
                return self.comprehension(start, pair, &T::RBrace);
            }
            items.push(pair);
            if !self.eat(&T::Comma) && !self.at(&T::RBrace) {
                return Err(self.expected("`,` or `}` in the dict"));
            }
        }
        self.bump();
        Ok(Expr {
            kind: ExprKind::Dict(items),
            span: self.since(start),
        })
    }
}
