use crate::pipeline::lexer::{self, FStrPiece};
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// Parse each embedded expression of an f-string with a sub-lexer that
    /// starts at its offset in the file, so spans point into the f-string.
    pub(crate) fn fstring(&mut self, pieces: &[FStrPiece]) -> Vec<Node> {
        let mut parts = Vec::new();
        for piece in pieces {
            match piece {
                FStrPiece::Lit(value, span) => parts.push(Node::leaf(Kind::FstrLit, value, *span)),
                FStrPiece::Expr(span, spec) => {
                    let lexed = lexer::lex_fstring_expr(self.src, *span);
                    self.diags.extend(lexed.diagnostics);
                    let mut sub = Parser::new(self.file, self.src, lexed.tokens);
                    sub.embedded = true;
                    sub.depth = self.depth;
                    sub.too_deep = self.too_deep;
                    let expr = match sub.expr() {
                        Ok(e) if sub.at_eof() => e,
                        Ok(_) => {
                            let _ = sub.expected("`}` to end the f-string expression");
                            Node::leaf(Kind::ErrorExpr, "", *span)
                        }
                        Err(Recover) => Node::leaf(Kind::ErrorExpr, "", *span),
                    };
                    self.diags.extend(sub.diags);
                    self.too_deep |= sub.too_deep;
                    let spec = spec
                        .as_ref()
                        .map(crate::constructs::strings::FormatSpec::node);
                    parts.push(v::FstrExpr::new(expr.span, expr, spec));
                }
            }
        }
        parts
    }
}
