use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// `fn(x, y: T) -> R => body`: the `fn` is the current token.
    pub(crate) fn lambda(&mut self) -> PResult<Node> {
        let fn_tok = self.bump();
        self.expect(&T::LParen, "`(` after `fn`")?;
        let mut params = Vec::new();
        while !self.at(&T::RParen) {
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a parameter name"));
            };
            let name_tok = self.bump();
            let name = Node::leaf(Kind::Name, &n, name_tok.span);
            let ty = if self.eat(&T::Colon) {
                Some(self.type_expr()?)
            } else {
                None
            };
            params.push(v::Param::new(self.since(name.span.start), name, ty, None));
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the parameter list"));
            }
        }
        self.bump();
        let mut ret = None;
        if self.at(&T::Arrow) {
            if self.fat_arrow_follows() {
                self.bump();
                ret = Some(self.type_expr()?);
                if self.at(&T::Raises) {
                    let r = self.raises_clause()?;
                    if !self.line_has_lexer_error() && !self.in_unclosed(r.span.start) {
                        self.diags.push(
                            Diagnostic::error(
                                r.span,
                                "a lambda's `raises` is inferred from its body",
                            )
                            .with_primary_label("remove this"),
                        );
                    }
                }
            } else {
                let arrow = self.bump();
                if !self.line_has_lexer_error() && !self.in_unclosed(arrow.span.start) {
                    self.diags.push(
                        Diagnostic::error(arrow.span, "a lambda's body comes after `=>`, not `->`")
                            .with_primary_label("write `=>` here")
                            .with_note(
                                "`->` comes before a return type, as in `fn(x: int) -> int => x + 1`",
                            ),
                    );
                }
                let body = self.expr()?;
                return Ok(Self::lambda_node(fn_tok.span, params, None, body));
            }
        }
        self.expect(&T::FatArrow, "`=>` and the body of the lambda")?;
        let body = self.expr()?;
        Ok(Self::lambda_node(fn_tok.span, params, ret, body))
    }

    fn lambda_node(fn_span: Span, params: Vec<Node>, ret: Option<Node>, body: Node) -> Node {
        let span = fn_span.to(body.span);
        let kw = Some(Node::leaf(Kind::Keyword, "fn", fn_span));
        v::Lambda::new(span, kw, v::Params::new(span, params), ret, body)
    }
}
