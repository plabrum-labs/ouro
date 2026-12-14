use ouro_rt::syntax::Kind;

use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{DeclDraft, Parser};

impl Parser<'_> {
    /// `type Name = Type`, through the end of the line.
    pub(crate) fn type_decl(&mut self) -> Option<DeclDraft> {
        let head_tok = self.bump();
        let name = self.decl_name("a type name after `type`")?;
        let mut decl = DeclDraft::new(Kind::Type, head_tok.span, name);
        let parsed = (|| {
            if self.at(&T::LBracket) {
                return Err(self.error_here("generic type declarations aren't supported yet"));
            }
            self.expect(
                &T::Assign,
                "`=` after the type name, as in `type Name = str`",
            )?;
            decl.value = Some(self.type_expr()?);
            self.line_end()
        })();
        if parsed.is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(head_tok.span.start);
        Some(decl)
    }
}
