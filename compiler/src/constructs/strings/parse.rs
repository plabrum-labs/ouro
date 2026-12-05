use crate::pipeline::ast::*;
use crate::pipeline::lexer::{self, FStrPiece};
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// Parse each embedded expression of an f-string with a sub-lexer that
    /// starts at its offset in the file, so spans point into the f-string.
    pub(crate) fn fstring(&mut self, pieces: &[FStrPiece]) -> Vec<FStrPart> {
        let mut parts = Vec::new();
        for piece in pieces {
            match piece {
                FStrPiece::Lit(value, span) => parts.push(FStrPart::Lit {
                    value: value.clone(),
                    span: *span,
                }),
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
                            Expr {
                                kind: ExprKind::Error,
                                span: *span,
                            }
                        }
                        Err(Recover) => Expr {
                            kind: ExprKind::Error,
                            span: *span,
                        },
                    };
                    self.diags.extend(sub.diags);
                    self.too_deep |= sub.too_deep;
                    parts.push(FStrPart::Expr(expr, spec.clone()));
                }
            }
        }
        parts
    }
}
