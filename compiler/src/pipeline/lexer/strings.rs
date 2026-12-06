use super::*;

impl<'a> Lexer<'a> {
    /// Lex a string or f-string literal. `start` is where its prefix began;
    /// the lexer is at the opening quote.
    pub(super) fn string(&mut self, start: usize, is_f: bool) {
        let quote = self.bump().unwrap();
        let mut pieces = Vec::new();
        let mut lit = String::new();
        let mut lit_start = self.pos;
        let mut ok = true;
        loop {
            let Some(c) = self.peek() else {
                self.unterminated(start, quote);
                ok = false;
                break;
            };
            match c {
                '\n' => {
                    self.unterminated(start, quote);
                    ok = false;
                    break;
                }
                '\r' if self.peek_at(1) == Some('\n') => {
                    self.unterminated(start, quote);
                    ok = false;
                    break;
                }
                c if c == quote => {
                    if is_f && !lit.is_empty() {
                        pieces.push(FStrPiece::Lit(
                            std::mem::take(&mut lit),
                            self.span(lit_start, self.pos),
                        ));
                    }
                    self.bump();
                    break;
                }
                '\\' => {
                    if !self.escape(&mut lit) {
                        ok = false;
                    }
                }
                '{' if is_f => {
                    if self.peek_at(1) == Some('{') {
                        self.bump();
                        self.bump();
                        lit.push('{');
                        continue;
                    }
                    if !lit.is_empty() {
                        pieces.push(FStrPiece::Lit(
                            std::mem::take(&mut lit),
                            self.span(lit_start, self.pos),
                        ));
                    }
                    match self.fstring_expr(quote) {
                        Some(Some(piece)) => pieces.push(piece),
                        Some(None) => ok = false,
                        None => {
                            ok = false;
                            // Unterminated braces: the string ends here too.
                            break;
                        }
                    }
                    lit_start = self.pos;
                }
                '}' if is_f => {
                    if self.peek_at(1) == Some('}') {
                        self.bump();
                        self.bump();
                        lit.push('}');
                        continue;
                    }
                    let at = self.pos;
                    self.bump();
                    self.error(
                        at,
                        self.pos,
                        "single `}` in an f-string; write `}}` for a literal brace",
                    );
                    ok = false;
                }
                _ => {
                    self.bump();
                    lit.push(c);
                }
            }
        }
        let end = self.pos;
        let kind = if !ok {
            TokenKind::Error
        } else if is_f {
            TokenKind::FStr(pieces)
        } else {
            TokenKind::Str(lit)
        };
        self.push(kind, start, end);
    }

    /// Lex a `"""` docstring; the lexer is at the opening quotes. The body is
    /// kept as written (`\r\n` becomes `\n`) and may span lines, so it makes
    /// no NEWLINE/INDENT tokens. Escapes are the same as in `"..."`.
    pub(super) fn docstring(&mut self, start: usize) {
        for _ in 0..3 {
            self.bump();
        }
        let mut text = String::new();
        let mut ok = true;
        loop {
            match self.peek() {
                None => {
                    self.report(
                        Diagnostic::error(
                            self.span(start, start + 3),
                            "this docstring is missing its closing `\"\"\"`",
                        )
                        .with_note("a docstring ends with `\"\"\"`"),
                    );
                    ok = false;
                    break;
                }
                Some('"') if self.peek_at(1) == Some('"') && self.peek_at(2) == Some('"') => {
                    for _ in 0..3 {
                        self.bump();
                    }
                    break;
                }
                Some('\\') => {
                    if !self.escape(&mut text) {
                        ok = false;
                    }
                }
                Some('\r') if self.peek_at(1) == Some('\n') => {
                    self.bump();
                }
                Some(c) => {
                    self.bump();
                    text.push(c);
                }
            }
        }
        let kind = if ok {
            TokenKind::DocStr(text)
        } else {
            TokenKind::Error
        };
        self.push(kind, start, self.pos);
    }

    pub(super) fn unterminated(&mut self, start: usize, quote: char) {
        let line_end = self.pos;
        // A bracket left open on this line is cut off by the same slip.
        if !self.brackets.is_empty() {
            self.unclosed_reported = true;
        }
        self.report(
            Diagnostic::error(
                self.span(start, line_end),
                format!("this string is missing its closing `{quote}`"),
            )
            .with_note("strings must end on the line they start"),
        );
    }

    /// Lex the placeholder `{expr}` or `{expr:spec}` of an f-string; the
    /// lexer is at `{`. Returns `None` if the braces are never closed (the
    /// string is then unterminated too), `Some(None)` if the expression was
    /// malformed but the braces were closed, and `Some(Some(piece))`
    /// otherwise. A malformed format spec is reported and dropped; the
    /// expression is still returned so it gets checked.
    pub(super) fn fstring_expr(&mut self, quote: char) -> Option<Option<FStrPiece>> {
        let open = self.pos;
        self.bump();
        let expr_start = self.pos;
        let mut depth = 0usize;
        let mut nested_quote = false;
        // Where the expression ends: `:` (a spec), `!` (a conversion) or
        // `=` (the debug form), at bracket depth 0.
        let mut stop = None;
        while let Some(c) = self.peek() {
            match c {
                '\n' => break,
                c if c == quote => {
                    if self.nested_same_quote(quote) {
                        nested_quote = true;
                        continue;
                    }
                    break;
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                '}' if depth == 0 => break,
                '}' => depth -= 1,
                ':' if depth == 0 => {
                    stop = Some(self.pos);
                    break;
                }
                '!' if depth == 0 && self.peek_at(1) != Some('=') => {
                    stop = Some(self.pos);
                    break;
                }
                '=' if depth == 0 && self.is_debug_equals(expr_start) => {
                    stop = Some(self.pos);
                    break;
                }
                '"' | '\'' => {
                    // A nested string using the other quote character.
                    let q = c;
                    self.bump();
                    while let Some(n) = self.peek() {
                        if n == q || n == '\n' || n == quote {
                            break;
                        }
                        if n == '\\' {
                            self.bump();
                        }
                        self.bump();
                    }
                    if self.peek() == Some(q) {
                        self.bump();
                    }
                    continue;
                }
                _ => {}
            }
            self.bump();
        }
        let expr_end = self.pos;
        if stop.is_some() {
            // The spec is literal text up to the matching `}`; a nested
            // `{...}` is kept in it (and rejected below).
            let mut depth = 0usize;
            while let Some(c) = self.peek() {
                match c {
                    '\n' => break,
                    c if c == quote => break,
                    '{' => depth += 1,
                    '}' if depth == 0 => break,
                    '}' => depth -= 1,
                    _ => {}
                }
                self.bump();
            }
        }
        if self.peek() != Some('}') {
            self.error(
                open,
                open + 1,
                "this `{` in an f-string is never closed with `}`",
            );
            // Consume the rest of the string so its closing quote isn't
            // lexed as the start of a new one.
            if self.peek() == Some(quote) {
                self.bump();
            }
            return None;
        }
        let close = self.pos;
        self.bump();
        let spec = match stop {
            Some(at) if self.src[at..].starts_with(':') => self.format_spec(at + 1, close),
            Some(at) => {
                let text = &self.src[at..close];
                if text.trim() == "=" {
                    // `{x=}`: Python's debug form.
                    let name = self.src[expr_start..at].trim();
                    let simple =
                        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
                    let mut d = Diagnostic::error(
                        self.span(at, close),
                        "`=` after a name (Python's debug form) isn't supported in f-strings",
                    );
                    d = if simple {
                        d.with_note(format!("write `{name}={{{name}}}` instead"))
                    } else {
                        d.with_note("write the text out, as in `x={x}`")
                    };
                    self.report(d);
                } else {
                    // `{x!r}`: reported like any unsupported spec.
                    self.report(
                        Diagnostic::error(
                            self.span(at, close),
                            format!("unsupported format spec `{text}`"),
                        )
                        .with_note(SPEC_SUPPORTED_NOTE),
                    );
                }
                None
            }
            None => None,
        };
        if nested_quote {
            return Some(None);
        }
        if self.src[expr_start..expr_end].trim().is_empty() {
            self.error(open, self.pos, "empty `{}` in an f-string; put an expression inside, or write `{{` for a literal brace");
            return Some(None);
        }
        Some(Some(FStrPiece::Expr(self.span(expr_start, expr_end), spec)))
    }

    /// Inside an f-string's `{}` at bracket depth 0, the lexer is at `=`.
    /// Whether it is Python's debug form `{x=}` (an `=` that isn't part of
    /// `==`, `!=`, `<=` or `>=`, followed by the end of the placeholder).
    pub(super) fn is_debug_equals(&self, expr_start: usize) -> bool {
        let at = self.pos;
        let before = self.src[expr_start..at].chars().next_back();
        if matches!(before, Some('=' | '!' | '<' | '>')) {
            return false;
        }
        let after = self.src[at + 1..self.end].trim_start_matches([' ', '\t']);
        matches!(after.chars().next(), Some('}' | ':' | '!'))
    }

    /// Parse the format spec `src[start..end]` (JC-002):
    /// `[<|>][0][width][,]`. Reports and returns `None` if it is malformed.
    pub(super) fn format_spec(&mut self, start: usize, end: usize) -> Option<FormatSpec> {
        let text = &self.src[start..end];
        let span = self.span(start, end);
        if text.is_empty() {
            // Point at the `:`.
            self.error(start - 1, start, "empty format spec; remove the `:`");
            return None;
        }
        let unsupported = |note: Option<&str>| {
            let mut d = Diagnostic::error(span, format!("unsupported format spec `{text}`"))
                .with_note(SPEC_SUPPORTED_NOTE);
            if let Some(n) = note {
                d = d.with_note(n);
            }
            d
        };
        if text.contains(['{', '}']) {
            self.report(unsupported(Some(
                "the width must be a number written in the spec",
            )));
            return None;
        }
        let b = text.as_bytes();
        let mut i = 0;
        let align = match b.first() {
            Some(b'<') => Some(Align::Left),
            Some(b'>') => Some(Align::Right),
            _ => None,
        };
        if align.is_some() {
            i += 1;
        }
        let zero = b.get(i) == Some(&b'0');
        if zero {
            i += 1;
        }
        let digits_start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let digits = &text[digits_start..i];
        let grouping = b.get(i) == Some(&b',');
        if grouping {
            i += 1;
        }
        let mut precision = None;
        if b.get(i) == Some(&b'.') {
            let pstart = i + 1;
            let mut j = pstart;
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            if j > pstart && b.get(j) == Some(&b'f') && j + 1 == b.len() {
                match text[pstart..j].parse::<u32>() {
                    Ok(n) if n <= 100 => precision = Some(n),
                    _ => {
                        self.report(Diagnostic::error(
                            span,
                            format!(
                                "precision `.{}f` is too large; the most Ouro allows is 100",
                                text[pstart..j].trim_start_matches('0')
                            ),
                        ));
                        return None;
                    }
                }
                i = b.len();
            }
        }
        if i != b.len() || digits.starts_with('0') {
            self.report(unsupported(None));
            return None;
        }
        if zero && (align.is_some() || grouping || digits.is_empty()) {
            self.report(Diagnostic::error(
                span,
                "`0` (zero-padding) needs a width and can't be combined with `<`, `>` or `,`",
            ));
            return None;
        }
        let width = if digits.is_empty() {
            None
        } else {
            match digits.parse::<i64>() {
                Ok(w) => Some(w),
                Err(_) => {
                    self.report(
                        Diagnostic::error(
                            span,
                            "this format spec width is too large for a 64-bit `int`",
                        )
                        .with_note(int_too_large_note()),
                    );
                    return None;
                }
            }
        };
        Some(FormatSpec {
            align,
            zero,
            width,
            grouping,
            precision,
            span,
        })
    }

    /// Inside an f-string's `{}`, the lexer is at the f-string's own quote.
    /// If the rest of the line reads like a nested string using that quote
    /// (`f"{"a"}"`: a matching quote follows, and a `}` after it), report
    /// it, skip the nested string, and return true. Otherwise the f-string
    /// really ends here (`f"{x"`), and nothing is consumed.
    pub(super) fn nested_same_quote(&mut self, quote: char) -> bool {
        let at = self.pos;
        let line_end = self.src[at..]
            .find('\n')
            .map_or(self.end, |n| (at + n).min(self.end));
        let rest = &self.src[at + 1..line_end];
        let Some(close) = rest.find(quote) else {
            return false;
        };
        if !rest[close + 1..].contains('}') {
            return false;
        }
        let inner = &rest[..close];
        let other = if quote == '"' { '\'' } else { '"' };
        let escaped = inner.replace(other, &format!("\\{other}"));
        self.error(
            at,
            at + 1,
            format!(
                "a string inside an f-string `{{}}` can't use the same quote as the f-string; use `{other}{escaped}{other}`"
            ),
        );
        self.pos = at + 1 + close + 1;
        true
    }

    /// Lex one escape sequence (the lexer is at `\`), appending its value.
    pub(super) fn escape(&mut self, out: &mut String) -> bool {
        let start = self.pos;
        self.bump();
        let Some(c) = self.peek() else { return true };
        if c == '\n' {
            // Let the caller report the unterminated string.
            return true;
        }
        self.bump();
        let simple = match c {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            '0' => Some('\0'),
            'a' => Some('\x07'),
            'b' => Some('\x08'),
            'f' => Some('\x0c'),
            'v' => Some('\x0b'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            _ => None,
        };
        if let Some(v) = simple {
            out.push(v);
            return true;
        }
        let hex_len = match c {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => {
                self.error(start, self.pos, format!("unknown escape sequence `\\{c}`"));
                return false;
            }
        };
        let mut value = 0u32;
        for _ in 0..hex_len {
            match self.peek().and_then(|d| d.to_digit(16)) {
                Some(d) => {
                    value = value * 16 + d;
                    self.bump();
                }
                None => {
                    self.error(
                        start,
                        self.pos,
                        format!("`\\{c}` must be followed by {hex_len} hex digits"),
                    );
                    return false;
                }
            }
        }
        match char::from_u32(value) {
            Some(ch) => {
                out.push(ch);
                true
            }
            None => {
                self.error(
                    start,
                    self.pos,
                    "this escape is not a valid Unicode character",
                );
                false
            }
        }
    }
}

/// The note on every "unsupported format spec" error.
const SPEC_SUPPORTED_NOTE: &str = "Ouro supports `<` or `>`, a width, `0` for zero-padding, `,` for thousands, and `.Nf` for floats (e.g. `{x:>8.2f}`)";
