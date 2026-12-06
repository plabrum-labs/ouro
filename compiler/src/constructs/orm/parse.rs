use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{PResult, Parser};

impl Parser<'_> {
    /// The `:` and indented field body of a `model`, after its settings.
    pub(crate) fn model_body(&mut self, decl: &mut Decl) -> PResult<()> {
        self.colon_or_missing("after the model header")?;
        if !self.at(&T::Newline) {
            return Err(self.error_here("the body of a model must start on a new, indented line"));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(
                span,
                "expected an indented model body with at least one field",
            );
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        let mut members = Vec::new();
        if self
            .nested(|p| {
                p.members_until_dedent(&mut members);
                Ok(())
            })
            .is_err()
        {
            self.skip_rest_of_block();
        }
        decl.members = members;
        Ok(())
    }
}
