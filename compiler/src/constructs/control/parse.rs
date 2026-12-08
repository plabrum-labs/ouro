use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    pub(crate) fn return_stmt(&mut self) -> StmtKind {
        self.bump();
        if self.at_line_end() {
            self.eat(&T::Newline);
            return StmtKind::Return(None);
        }
        let at = self.span().start;
        match self.expr() {
            Ok(e) => self.line_end_or_skip(StmtKind::Return(Some(e))),
            Err(Recover) => {
                self.skip_stmt();
                // Keep the `return` so later stages don't report a missing
                // return on top of the syntax error.
                StmtKind::Return(Some(self.error_expr(at)))
            }
        }
    }

    pub(crate) fn simple_stmt(&mut self) -> StmtKind {
        let lhs = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                return StmtKind::Error;
            }
        };
        let lhs = if self.at(&T::Comma) && matches!(lhs.kind, ExprKind::Name(_)) {
            let start = lhs.span.start;
            let mut items = vec![lhs];
            while self.eat(&T::Comma) {
                match self.expr() {
                    Ok(e) => items.push(e),
                    Err(Recover) => {
                        self.skip_stmt();
                        return StmtKind::Error;
                    }
                }
            }
            if !self.at(&T::Assign) {
                let _ = self.expected("`=` after the names");
                self.skip_stmt();
                return StmtKind::Error;
            }
            Expr {
                kind: ExprKind::Tuple(items),
                span: self.since(start),
            }
        } else {
            lhs
        };
        match self.peek().clone() {
            // `x: T = e` needs a name before the `:`; anything else (often
            // a misspelled keyword, as in `iff x:`) is a stray `:`.
            T::Colon if !matches!(lhs.kind, ExprKind::Name(_)) => {
                self.line_end_or_skip(StmtKind::Expr(lhs))
            }
            T::Assign | T::Colon => {
                let Some(target) = self.bind_target(&lhs) else {
                    self.skip_stmt();
                    return StmtKind::Error;
                };
                let ty = if self.eat(&T::Colon) {
                    match self.type_expr() {
                        Ok(t) => Some(t),
                        Err(Recover) => {
                            self.skip_stmt();
                            return StmtKind::Let {
                                target,
                                ty: None,
                                value: self.error_expr(lhs.span.start),
                                except: None,
                            };
                        }
                    }
                } else {
                    None
                };
                if !self.at(&T::Assign) {
                    let _ = if ty.is_some() && self.at_line_end() {
                        self.error_here("a binding needs a value, as in `x: int = 0`")
                    } else {
                        self.expected("`=`")
                    };
                    self.skip_stmt();
                    return StmtKind::Let {
                        target,
                        ty,
                        value: self.error_expr(lhs.span.start),
                        except: None,
                    };
                }
                self.bump();
                if ty.is_none() && self.at(&T::Yield) {
                    return self.yield_stmt(Some(target));
                }
                let at = self.span().start;
                match self.expr() {
                    Ok(value) => {
                        let except = if self.at(&T::Except) {
                            match self.except_clause() {
                                Some(e) => Some(e),
                                None => {
                                    return StmtKind::Let {
                                        target,
                                        ty,
                                        value,
                                        except: None,
                                    };
                                }
                            }
                        } else {
                            None
                        };
                        if except.is_some() {
                            // The block has consumed its own line end.
                            StmtKind::Let {
                                target,
                                ty,
                                value,
                                except,
                            }
                        } else {
                            self.line_end_or_skip(StmtKind::Let {
                                target,
                                ty,
                                value,
                                except: None,
                            })
                        }
                    }
                    Err(Recover) => {
                        self.skip_stmt();
                        StmtKind::Let {
                            target,
                            ty,
                            value: self.error_expr(at),
                            except: None,
                        }
                    }
                }
            }
            T::AugAssign(op) => {
                let op_span = self.span();
                let line_end = self.tokens[self.pos..]
                    .iter()
                    .find(|t| matches!(t.kind, T::Newline | T::Eof))
                    .map(|t| t.span.start)
                    .unwrap_or(self.src.len());
                let text = self.src[lhs.span.start..line_end].trim();
                let shown = if text.chars().count() <= 40 {
                    text.to_string()
                } else {
                    format!("{} {op} ...", &self.src[lhs.span.start..lhs.span.end])
                };
                self.error_at(
                    op_span,
                    format!("bindings are immutable; write a new name instead of `{shown}`"),
                );
                self.skip_stmt();
                StmtKind::Error
            }
            _ => self.line_end_or_skip(StmtKind::Expr(lhs)),
        }
    }

    pub(crate) fn bind_target(&mut self, lhs: &Expr) -> Option<BindTarget> {
        match &lhs.kind {
            ExprKind::Name(n) if n == "_" => Some(BindTarget::Discard(lhs.span)),
            ExprKind::Name(n) => Some(BindTarget::Name(Ident {
                name: n.clone(),
                span: lhs.span,
            })),
            ExprKind::Error => None,
            ExprKind::Tuple(items) => {
                let mut targets = Vec::new();
                for item in items {
                    match &item.kind {
                        ExprKind::Name(n) if n == "_" => {
                            targets.push(BindTarget::Discard(item.span))
                        }
                        ExprKind::Name(n) => targets.push(BindTarget::Name(Ident {
                            name: n.clone(),
                            span: item.span,
                        })),
                        _ => {
                            self.error_at(
                                item.span,
                                "a tuple can only be taken apart into names and `_`",
                            );
                            return None;
                        }
                    }
                }
                Some(BindTarget::Tuple(targets, lhs.span))
            }
            ExprKind::Field { base, name } => {
                let line_end = self.tokens[self.pos..]
                    .iter()
                    .find(|t| matches!(t.kind, T::Newline | T::Eof))
                    .map(|t| t.span.start)
                    .unwrap_or(self.src.len());
                let value = self.src[self.span().end.min(line_end)..line_end].trim();
                let base = &self.src[base.span.start..base.span.end];
                let value = if value.is_empty() || value.chars().count() > 30 {
                    "..."
                } else {
                    value
                };
                let d = Diagnostic::error(
                    lhs.span,
                    "records are immutable, so a field can't be reassigned",
                )
                .with_note(format!(
                    "make an updated copy with `replace({base}, {}={value})`",
                    name.name
                ));
                if !self.line_has_lexer_error() {
                    self.diags.push(d);
                }
                None
            }
            ExprKind::Index { .. } => {
                self.error_at(lhs.span, "elements can't be assigned; values are immutable");
                None
            }
            _ => {
                self.error_at(lhs.span, "only a name can be bound with `=`");
                None
            }
        }
    }

    /// The condition and block of an `if` or `elif` (the keyword has been
    /// consumed).
    pub(crate) fn cond_block(&mut self, start: usize, context: &str) -> CondBlock {
        let cond_at = self.span().start;
        let cond = match self.header_expr() {
            Ok(e) if self.at(&T::Assign) => {
                let span = self.span();
                self.error_at(span, "use `==` to compare values; `=` binds a name");
                if self.skip_to_colon_on_line() {
                    // The half before `=` isn't the intended condition; keep
                    // it as an error node so the checker says nothing more.
                    Expr {
                        kind: ExprKind::Error,
                        span: e.span,
                    }
                } else {
                    return self.failed_branch(start);
                }
            }
            Ok(e) => e,
            Err(Recover) => {
                if self.skip_to_colon_on_line() {
                    self.error_expr(cond_at)
                } else {
                    return self.failed_branch(start);
                }
            }
        };
        let colon = self.colon_or_missing(context);
        // Without its `:` the header is probably half-typed: its names
        // aren't worth checking.
        let cond = if self.colon_was_missing {
            Expr {
                kind: ExprKind::Error,
                span: cond.span,
            }
        } else {
            cond
        };
        let body = match colon {
            Ok(_) => self.block(context),
            Err(Recover) => return self.failed_branch(start),
        };
        CondBlock {
            cond,
            body,
            span: self.since(start),
        }
    }

    /// A branch whose header could not be parsed: skip it and stand in a
    /// body that later stages treat as unknown.
    pub(crate) fn failed_branch(&mut self, start: usize) -> CondBlock {
        let at = self.prev_end;
        self.skip_stmt();
        let span = self.sp(start, at);
        CondBlock {
            cond: Expr {
                kind: ExprKind::Error,
                span,
            },
            body: Block {
                stmts: vec![Stmt {
                    kind: StmtKind::Error,
                    span,
                }],
                span,
            },
            span,
        }
    }

    pub(crate) fn if_stmt(&mut self) -> StmtKind {
        let start = self.bump().span.start;
        let mut branches = vec![self.cond_block(start, "after the `if` condition")];
        while self.at(&T::Elif) {
            let start = self.bump().span.start;
            branches.push(self.cond_block(start, "after the `elif` condition"));
        }
        let mut else_body = None;
        if self.at(&T::Else) {
            self.bump();
            else_body = Some(match self.colon_or_missing("after `else`") {
                Ok(_) => self.block("after `else`"),
                Err(Recover) => self.failed_branch(self.prev_end).body,
            });
        }
        StmtKind::If {
            branches,
            else_body,
        }
    }
}
