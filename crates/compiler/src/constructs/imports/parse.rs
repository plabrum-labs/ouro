use crate::constructs::imports::{Ident, Import, ImportKind, ModPath};
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// `import a.b` or `from a.b import x, y`.
    pub(crate) fn import(&mut self) -> Option<Import> {
        let kw = self.bump();
        let start = kw.span.start;
        let is_from = matches!(kw.kind, T::Reserved("from"));
        let parsed = (|| -> PResult<ImportKind> {
            let path = self.mod_path()?;
            if !is_from {
                self.line_end()?;
                return Ok(ImportKind::Module(path));
            }
            if !matches!(self.peek(), T::Reserved("import")) {
                return Err(self.expected("`import` after the module name"));
            }
            self.bump();
            let mut names = Vec::new();
            let paren = self.eat(&T::LParen);
            loop {
                if paren && !names.is_empty() && self.at(&T::RParen) {
                    break; // a trailing comma
                }
                match self.peek().clone() {
                    T::Name(n) => {
                        let t = self.bump();
                        names.push(Ident {
                            name: n,
                            span: t.span,
                        });
                    }
                    T::Star => {
                        let span = self.span();
                        self.error_at(span, "`import *` isn't allowed; list the names you need");
                        return Err(Recover);
                    }
                    _ => return Err(self.expected("a name to import")),
                }
                if !self.eat(&T::Comma) {
                    break;
                }
            }
            if paren && !self.eat(&T::RParen) {
                return Err(self.expected("`,` or `)` in the import list"));
            }
            self.line_end()?;
            Ok(ImportKind::From { path, names })
        })();
        match parsed {
            Ok(kind) => Some(Import {
                kind,
                span: self.since(start),
            }),
            Err(Recover) => {
                self.skip_line();
                None
            }
        }
    }

    pub(crate) fn mod_path(&mut self) -> PResult<ModPath> {
        let mut parts = Vec::new();
        loop {
            match self.peek().clone() {
                T::Name(n) => {
                    let t = self.bump();
                    parts.push(Ident {
                        name: n,
                        span: t.span,
                    });
                }
                _ => return Err(self.expected("a module name")),
            }
            if !self.eat(&T::Dot) {
                break;
            }
        }
        let span = parts[0].span.to(parts[parts.len() - 1].span);
        Ok(ModPath { parts, span })
    }
}
