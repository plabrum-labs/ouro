use super::*;

impl Parser<'_> {
    // ----- types --------------------------------------------------------

    pub(crate) fn type_expr(&mut self) -> PResult<Node> {
        let first = self.type_atom()?;
        if !self.at(&T::Pipe) {
            return Ok(first);
        }
        let start = first.span.start;
        let mut parts = vec![first];
        while self.eat(&T::Pipe) {
            parts.push(self.type_atom()?);
        }
        Ok(v::TUnion::new(self.since(start), parts))
    }

    /// The type arguments after an opening `[`, through the closing `]`.
    pub(crate) fn type_arg_list(&mut self) -> PResult<Vec<Node>> {
        let mut args = Vec::new();
        loop {
            args.push(self.type_expr()?);
            if !self.eat(&T::Comma) {
                break;
            }
            if self.at(&T::RBracket) {
                break;
            }
        }
        self.expect(&T::RBracket, "`]` after the type arguments")?;
        Ok(args)
    }

    pub(super) fn type_atom(&mut self) -> PResult<Node> {
        match self.peek().clone() {
            T::None => {
                let t = self.bump();
                Ok(Node::leaf(Kind::TNone, "", t.span))
            }
            T::Name(n) if n == "rust" && matches!(self.peek_nth(1), T::Dot) => {
                self.rust_type_atom()
            }
            T::Name(n) => {
                let t = self.bump();
                if self.at(&T::Dot) {
                    if let T::Name(member) = self.peek_nth(1).clone() {
                        return Err(self.error_here(format!(
                            "a type is written by its name: import it with `from {n} import {member}` and write `{member}`"
                        )));
                    }
                }
                let name = Node::leaf(Kind::Name, &n, t.span);
                let mut args = Vec::new();
                if self.eat(&T::LBracket) {
                    args = self.type_arg_list()?;
                }
                Ok(v::TName::new(self.since(t.span.start), name, args))
            }
            T::LBrace if !self.quotes.is_empty() => {
                let (i, span) = self.hole()?;
                Ok(Node::leaf(Kind::THole, &i.to_string(), span))
            }
            T::Fn => self.nested(|p| p.fn_type()),
            T::LParen => {
                let open = self.bump();
                let inner = self.nested(|p| p.type_expr())?;
                self.expect(&T::RParen, "`)` after the parenthesized type")?;
                Ok(v::TParen::new(self.since(open.span.start), inner))
            }
            _ => Err(self.expected("a type")),
        }
    }

    /// With the current token a `->` after a lambda's parameters: whether a
    /// `=>` follows on this expression's level (so a return type is there).
    pub(crate) fn fat_arrow_follows(&self) -> bool {
        let mut depth = 0usize;
        let mut i = self.pos + 1;
        while let Some(t) = self.tokens.get(i) {
            match &t.kind {
                T::FatArrow if depth == 0 => return true,
                T::LParen | T::LBracket | T::LBrace => depth += 1,
                T::RParen | T::RBracket | T::RBrace => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                T::Comma if depth == 0 => return false,
                T::Newline | T::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }
}
