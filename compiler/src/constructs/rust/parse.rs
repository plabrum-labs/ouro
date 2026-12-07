use crate::pipeline::ast::{Ident, TypeExpr, TypeExprKind};
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{PResult, Parser};

impl Parser<'_> {
    /// `rust.Name[T, ...]`, with the current token `rust`. The result is a
    /// `Name` whose name is the dotted `rust.Name`.
    pub(crate) fn rust_type_atom(&mut self) -> PResult<TypeExpr> {
        let first = self.bump();
        self.expect(&T::Dot, "`.` after `rust`")?;
        let T::Name(n) = self.peek().clone() else {
            return Err(self.expected("a Rust type name after `rust.`"));
        };
        self.bump();
        let name = Ident {
            name: format!("rust.{n}"),
            span: self.since(first.span.start),
        };
        let mut args = Vec::new();
        if self.eat(&T::LBracket) {
            args = self.type_arg_list()?;
        }
        Ok(TypeExpr {
            kind: TypeExprKind::Name { name, args },
            span: self.since(first.span.start),
        })
    }
}
