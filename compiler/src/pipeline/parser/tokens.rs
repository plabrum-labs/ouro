use super::*;

impl Parser<'_> {
    // ----- token access -------------------------------------------------

    pub(super) fn tok(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    pub(crate) fn peek(&self) -> &T {
        &self.tok().kind
    }

    pub(crate) fn peek_nth(&self, n: usize) -> &T {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind
    }

    pub(crate) fn span(&self) -> Span {
        self.tok().span
    }

    pub(crate) fn at(&self, kind: &T) -> bool {
        self.peek() == kind
    }

    pub(crate) fn at_eof(&self) -> bool {
        self.at(&T::Eof)
    }

    pub(crate) fn bump(&mut self) -> Token {
        let tok = self.tok().clone();
        if !matches!(tok.kind, T::Newline | T::Indent | T::Dedent | T::Eof) {
            self.prev_end = tok.span.end;
        }
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    pub(crate) fn eat(&mut self, kind: &T) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    pub(crate) fn sp(&self, start: usize, end: usize) -> Span {
        Span::new(self.file, start, end.max(start))
    }

    /// Span from `start` to the end of the last consumed token.
    pub(crate) fn since(&self, start: usize) -> Span {
        self.sp(start, self.prev_end)
    }

    pub(crate) fn at_line_end(&self) -> bool {
        matches!(self.peek(), T::Newline | T::Dedent | T::Eof)
    }

    // ----- diagnostics --------------------------------------------------

    /// Where an error about the current token should point: at the token,
    /// or just after the previous token if the current one is a line end.
    pub(super) fn error_span(&self) -> Span {
        match self.peek() {
            T::Newline | T::Dedent | T::Eof | T::Indent => Span::point(self.file, self.prev_end),
            _ => self.span(),
        }
    }

    pub(super) fn describe(&self) -> String {
        match self.peek() {
            T::Newline | T::Dedent => "the end of the line".into(),
            T::Eof if self.embedded => "`}`".into(),
            T::Eof => "the end of the file".into(),
            T::Indent => "an indented line".into(),
            T::Str(_) | T::FStr(_) => "a string".into(),
            T::DocStr(_) => "a docstring".into(),
            _ => format!("`{}`", &self.src[self.span().start..self.span().end]),
        }
    }

    /// Report `message` at the current token unless the lexer already
    /// reported it.
    pub(crate) fn error_here(&mut self, message: impl Into<String>) -> Recover {
        let span = self.error_span();
        if !self.line_has_lexer_error() && !self.in_unclosed(span.start) {
            self.diags.push(Diagnostic::error(span, message));
        }
        Recover
    }

    pub(crate) fn expected(&mut self, what: &str) -> Recover {
        let found = self.describe();
        let adjacent = matches!(self.peek(), T::Str(_) | T::FStr(_))
            && self.pos > 0
            && matches!(self.tokens[self.pos - 1].kind, T::Str(_) | T::FStr(_));
        if self.at(&T::Except) {
            return self.stray_except();
        }
        let before = self.diags.len();
        let r = self.error_here(format!("expected {what}, found {found}"));
        if adjacent && self.diags.len() > before {
            if let Some(d) = self.diags.pop() {
                self.diags.push(
                    d.with_note("Ouro doesn't join adjacent strings; use `+` to concatenate them"),
                );
            }
        }
        r
    }

    /// Whether `at` is inside a range left in doubt by an unclosed bracket.
    pub(crate) fn in_unclosed(&self, at: usize) -> bool {
        self.unclosed
            .iter()
            .any(|&(from, to)| from < at && at <= to)
    }

    pub(crate) fn error_at(&mut self, span: Span, message: impl Into<String>) {
        if !self.line_has_lexer_error() && !self.in_unclosed(span.start) {
            self.diags.push(Diagnostic::error(span, message));
        }
    }

    /// Whether the logical line around the current token contains a token
    /// the lexer already reported. The parser then stays quiet about that
    /// line: its trouble is almost always a consequence of the same mistake
    /// (an unmatched bracket, an unterminated string, ...).
    pub(crate) fn line_has_lexer_error(&self) -> bool {
        let here = self.pos.min(self.tokens.len() - 1);
        let is_break = |k: &T| matches!(k, T::Newline | T::Indent | T::Dedent | T::Eof);
        let back = self.tokens[..here]
            .iter()
            .rev()
            .take_while(|t| !is_break(&t.kind))
            .any(|t| t.kind == T::Error);
        back || self.tokens[here..]
            .iter()
            .take_while(|t| !is_break(&t.kind))
            .any(|t| t.kind == T::Error)
    }

    pub(crate) fn expect(&mut self, kind: &T, what: &str) -> PResult<Token> {
        if self.at(kind) {
            Ok(self.bump())
        } else {
            Err(self.expected(what))
        }
    }
}
