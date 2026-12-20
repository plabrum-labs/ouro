use super::*;

impl<'a> Lexer<'a> {
    /// Handle a `\n` at `nl` (already consumed).
    pub(super) fn newline(&mut self, nl: usize) {
        if self.mode == Mode::Embedded {
            return;
        }
        if !self.brackets.is_empty() {
            if !self.bracket_continues() {
                self.report_unclosed(nl);
                if self.abandoned.is_none() {
                    self.abandoned_from = self.unclosed.last().map_or(0, |r| r.0);
                }
                self.abandoned = Some(
                    self.abandoned
                        .map_or(self.line_indent, |a| a.min(self.line_indent)),
                );
            } else {
                return;
            }
        }
        if !self.last_is_line_end() {
            self.push(TokenKind::Newline, nl, nl + 1);
        }
        self.start_line();
    }

    /// Inside brackets at a line break: does the next non-blank line look
    /// like a continuation? It does not if it is indented no deeper than the
    /// line that opened the bracket (and does not start with a closing
    /// bracket), or if it starts with a keyword that only begins statements.
    pub(super) fn bracket_continues(&self) -> bool {
        let rest = &self.src[self.pos..self.end];
        for line in rest.split('\n') {
            let body = line.trim_start_matches([' ', '\t']);
            let body = body.trim_end_matches('\r');
            if body.is_empty() || body.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            let first = body.chars().next().unwrap();
            if matches!(first, ')' | ']' | '}') {
                return true;
            }
            if indent <= self.line_indent {
                return false;
            }
            let word: String = body
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            // `if`, `for` and `else` also continue a bracketed expression
            // (`a if c else b`, a comprehension), but a line that ends in
            // `:` is a statement header.
            if matches!(word.as_str(), "if" | "for" | "else") && body.trim_end().ends_with(':') {
                return false;
            }
            return !starts_statement_only(&word);
        }
        // Only blank lines remain: let `finish` report it.
        true
    }

    /// At the start of a physical line (outside brackets): measure its
    /// indentation and emit INDENT/DEDENT tokens. Blank and comment-only lines
    /// are skipped entirely.
    pub(super) fn start_line(&mut self) {
        loop {
            let line_start = self.pos;
            let mut width = 0;
            let mut tab_at = None;
            while let Some(c) = self.peek() {
                match c {
                    ' ' => width += 1,
                    '\t' => {
                        tab_at.get_or_insert(self.pos);
                        width += 4;
                    }
                    '\x0c' => {}
                    _ => break,
                }
                self.bump();
            }
            match self.peek() {
                None => return,
                Some('\n') => {
                    self.bump();
                    continue;
                }
                Some('\r') if self.peek_at(1) == Some('\n') => {
                    self.bump();
                    self.bump();
                    continue;
                }
                Some('#') => {
                    self.comment();
                    continue;
                }
                _ => {}
            }
            if let Some(tab) = tab_at {
                if !self.reported_tab {
                    self.reported_tab = true;
                    self.error(
                        tab,
                        tab + 1,
                        "tabs can't be used for indentation; indent with spaces",
                    );
                } else {
                    self.extra_tab_lines += 1;
                    let n = self.extra_tab_lines;
                    if let Some(d) = self
                        .diags
                        .iter_mut()
                        .find(|d| d.message.starts_with("tabs can't"))
                    {
                        d.notes = vec![format!(
                            "{n} more line{} in this file {} indented with tabs",
                            if n == 1 { "" } else { "s" },
                            if n == 1 { "is" } else { "are" }
                        )];
                    }
                }
            }
            self.prev_indent = self.line_indent;
            self.line_indent = width;
            self.indent_to(width, line_start);
            return;
        }
    }

    /// A line of this width is no longer inside the lines an abandoned
    /// bracket swallowed if it is not deeper than the line that opened it.
    pub(super) fn leave_abandoned(&mut self, width: usize, line_start: usize) {
        if self.abandoned.is_some_and(|a| width <= a) {
            self.abandoned = None;
            self.stretch_abandoned(line_start);
        }
    }

    /// The lines an abandoned bracket swallowed, up to `end`, are in doubt
    /// like the rest of its range: errors there are its fallout.
    pub(super) fn stretch_abandoned(&mut self, end: usize) {
        let from = self.abandoned_from;
        if let Some(r) = self.unclosed.iter_mut().find(|r| r.0 == from) {
            r.1 = r.1.max(end);
        }
    }

    pub(super) fn indent_to(&mut self, width: usize, line_start: usize) {
        let at = self.pos;
        let fits = |level: &Level| level.width == width || level.alias == Some(width);
        let top = *self.indents.last().unwrap();
        if fits(&top) {
            self.leave_abandoned(width, line_start);
            return;
        }
        if width > top.width {
            self.indents.push(Level { width, alias: None });
            self.push(TokenKind::Indent, line_start, at);
            return;
        }
        if self.indents.iter().any(fits) {
            self.leave_abandoned(width, line_start);
            while !fits(self.indents.last().unwrap()) {
                self.indents.pop();
                self.push(TokenKind::Dedent, at, at);
            }
            return;
        }
        // The width matches no enclosing block. Treat the line as continuing
        // the innermost block it could belong to (the shallowest level deeper
        // than `width`), and let that block accept this width from now on, so
        // neither this width nor the original one is reported again.
        if self.abandoned.is_none_or(|a| width <= a) {
            self.leave_abandoned(width, line_start);
            self.error(
                line_start,
                at,
                "this line's indentation doesn't match any enclosing block",
            );
        }
        while self.indents[self.indents.len() - 2].width > width {
            self.indents.pop();
            self.push(TokenKind::Dedent, at, at);
        }
        // `width` now lies between the top level and the one below it.
        // Attach the line to whichever is nearer (the inner one on a tie, so
        // names bound above it stay visible), but never to the top level:
        // an indented line is never top-level.
        let upper = self.indents[self.indents.len() - 1].width;
        let lower = self.indents[self.indents.len() - 2].width;
        if self.indents.len() > 2 && width - lower < upper - width {
            self.indents.pop();
            self.push(TokenKind::Dedent, at, at);
        }
        self.indents.last_mut().unwrap().alias = Some(width);
    }
}
