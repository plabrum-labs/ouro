use super::*;

impl Parser<'_> {
    // ----- blocks and statements ----------------------------------------

    /// Parse an indented block; the `:` has been consumed (or reported
    /// missing). Always returns a block; errors are reported inside.
    pub(crate) fn block(&mut self, context: &str) -> Block {
        let start = self.prev_end;
        let mut reported = false;
        if !self.at(&T::Newline) {
            let _ = self.error_here("the body of a block must start on a new, indented line");
            reported = true;
            self.skip_line();
        } else {
            self.bump();
        }
        if !self.at(&T::Indent) {
            if !reported {
                let span = match self.peek() {
                    T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                    _ => self.span(),
                };
                self.error_at(span, format!("expected an indented block {context}"));
            }
            return Block {
                stmts: vec![Stmt {
                    kind: StmtKind::Error,
                    span: Span::point(self.file, start),
                }],
                span: Span::point(self.file, start),
            };
        }
        self.bump();
        let mut stmts = Vec::new();
        let nested = self.nested(|p| {
            p.stmts_until_dedent(&mut stmts);
            Ok(())
        });
        if nested.is_err() {
            // Too deep: skip the whole block.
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

    /// Skip to just after the `Dedent` that closes the current block.
    pub(crate) fn skip_rest_of_block(&mut self) {
        let mut depth = 1usize;
        loop {
            match self.peek() {
                T::Eof => return,
                T::Indent => depth += 1,
                T::Dedent => {
                    depth -= 1;
                    if depth == 0 {
                        self.bump();
                        return;
                    }
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// Parse statements until the `Dedent` closing the current block, and
    /// consume it.
    pub(super) fn stmts_until_dedent(&mut self, stmts: &mut Vec<Stmt>) {
        loop {
            match self.peek() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    // Over-indented lines: report once, then parse them as
                    // part of this block so their contents still count.
                    self.bump();
                    // One error says enough (none, if the line above already
                    // has one).
                    let after_error = stmts.last().is_some_and(|s| s.kind == StmtKind::Error);
                    if !after_error {
                        let _ = self.error_here("unexpected indentation");
                    }
                    let before = self.diags.len();
                    let mut orphans = Vec::new();
                    self.stmts_until_dedent(&mut orphans);
                    let bare_return =
                        matches!(stmts.last().map(|s| &s.kind), Some(StmtKind::Return(None)));
                    let half_typed = stmts.last().is_some_and(Stmt::ends_with_name);
                    if self.diags.len() > before || after_error || bare_return || half_typed {
                        // The lines are the orphaned rest of a line that was
                        // edited, not code: what they say is dropped, and
                        // so is what the line above says.
                        self.diags.truncate(before);
                        if let Some(last) = stmts.last_mut() {
                            last.forget_expression();
                        }
                    } else {
                        // Over-indented but fine: keep their contents.
                        stmts.extend(orphans);
                    }
                }
                _ => {
                    let after_error = stmts.last().is_some_and(|s| s.kind == StmtKind::Error);
                    stmts.push(self.stmt(after_error));
                }
            }
        }
    }

    /// One statement. `after_error`: the previous statement in this block
    /// failed to parse.
    pub(crate) fn stmt(&mut self, after_error: bool) -> Stmt {
        let start = self.span().start;
        let kind = match self.peek().clone() {
            T::Pass => {
                self.bump();
                self.line_end_or_skip(StmtKind::Pass)
            }
            T::Return => self.return_stmt(),
            T::Raise => self.raise_stmt(),
            T::Try => self.try_stmt(),
            T::Yield => self.yield_stmt(None),
            T::With => self.with_stmt(),
            T::Except => {
                let _ = self.stray_except();
                self.skip_stmt();
                StmtKind::Error
            }
            T::If => self.if_stmt(),
            T::Name(w) if w == "match" && self.at_match_stmt() => self.match_stmt(),
            T::Name(w)
                if w == "match"
                    && self.peek_nth(1) == &T::Newline
                    && self.peek_nth(2) == &T::Indent =>
            {
                self.bump();
                let _ = self.error_here("expected an expression after `match`");
                self.skip_stmt();
                StmtKind::Error
            }
            T::Elif | T::Else => {
                let word = if self.at(&T::Elif) { "elif" } else { "else" };
                let span = self.span();
                // Right after a statement that failed, this is most likely
                // the rest of a broken `if` chain: already reported.
                if !after_error {
                    self.error_at(span, format!("`{word}` without a matching `if`"));
                }
                self.skip_stmt();
                StmtKind::Error
            }
            T::Def => {
                let span = self.span();
                self.error_at(
                    span,
                    "functions can't be defined inside other functions; move this `def` to the top level",
                );
                self.skip_stmt();
                StmtKind::Error
            }
            T::Reserved(w) => {
                let span = self.span();
                self.error_at(span, reserved_message(w));
                self.skip_stmt();
                StmtKind::Error
            }
            T::For => {
                let span = self.span();
                self.error_at(span, reserved_message("for"));
                self.skip_stmt();
                StmtKind::Error
            }
            _ => self.simple_stmt(),
        };
        Stmt {
            kind,
            span: self.since(start),
        }
    }

    /// Expect the end of the line. On failure, report, skip the line, and
    /// return `Error`; otherwise return `kind`.
    pub(crate) fn line_end_or_skip(&mut self, kind: StmtKind) -> StmtKind {
        match self.line_end() {
            Ok(()) => kind,
            Err(Recover) => {
                self.skip_stmt();
                StmtKind::Error
            }
        }
    }

    pub(crate) fn line_end(&mut self) -> PResult<()> {
        match self.peek() {
            T::Newline => {
                self.bump();
                Ok(())
            }
            T::Dedent | T::Eof => Ok(()),
            _ => Err(self.expected("the end of the line")),
        }
    }

    pub(crate) fn error_expr(&self, at: usize) -> Expr {
        Expr {
            kind: ExprKind::Error,
            span: self.sp(at, self.prev_end.max(at)),
        }
    }
}
