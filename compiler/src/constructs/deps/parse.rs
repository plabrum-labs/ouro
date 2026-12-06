//! Parsing a `dependency` body: a block that may start with a docstring.

use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::Parser;

impl Parser<'_> {
    /// The body after the `:` of a `dependency`. A docstring on the first
    /// line is the description; the rest is an ordinary block.
    pub(crate) fn dependency_body(&mut self, decl: &mut Decl, context: &str) -> Block {
        let has_doc = self.at(&T::Newline)
            && self.peek_nth(1) == &T::Indent
            && matches!(self.peek_nth(2), T::DocStr(_))
            && self.peek_nth(3) == &T::Newline;
        if !has_doc {
            return self.block(context);
        }
        let start = self.prev_end;
        self.bump();
        self.bump();
        if let T::DocStr(text) = self.peek().clone() {
            let span = self.bump().span;
            decl.doc = Some(DocString { text, span });
        }
        self.bump();
        let mut stmts = Vec::new();
        if self
            .nested(|p| {
                p.stmts_until_dedent(&mut stmts);
                Ok(())
            })
            .is_err()
        {
            self.skip_rest_of_block();
            stmts.push(Stmt {
                kind: StmtKind::Error,
                span: Span::point(self.file, start),
            });
        }
        let span = match (stmts.first(), stmts.last()) {
            (Some(a), Some(b)) => a.span.to(b.span),
            _ => Span::point(self.file, start),
        };
        Block { stmts, span }
    }
}
