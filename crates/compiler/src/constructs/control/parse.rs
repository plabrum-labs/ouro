use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    pub(crate) fn return_stmt(&mut self) -> Node {
        let kw = self.bump().span;
        if self.at_line_end() {
            self.eat(&T::Newline);
            return v::Return::new(kw, None);
        }
        let at = self.span().start;
        match self.expr() {
            Ok(e) => {
                let r = v::Return::new(kw, Some(e));
                self.line_end_or_skip(r)
            }
            Err(Recover) => {
                self.skip_stmt();
                // Keep the `return` so later stages don't report a missing
                // return on top of the syntax error.
                v::Return::new(kw, Some(self.error_expr(at)))
            }
        }
    }

    /// `target: ty = value except ...`; its span is set by `stmt`.
    fn let_node(&self, target: Node, ty: Option<Node>, value: Node, except: Option<Node>) -> Node {
        v::Let::new(
            Span::point(self.file, self.prev_end),
            target,
            ty,
            value,
            except,
        )
    }

    pub(crate) fn simple_stmt(&mut self) -> Node {
        let lhs = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                return self.stmt_error();
            }
        };
        let lhs = if self.at(&T::Comma) && lhs.kind == Kind::Name {
            let start = lhs.span.start;
            let mut items = vec![lhs];
            while self.eat(&T::Comma) {
                match self.expr() {
                    Ok(e) => items.push(e),
                    Err(Recover) => {
                        self.skip_stmt();
                        return self.stmt_error();
                    }
                }
            }
            if !self.at(&T::Assign) {
                let _ = self.expected("`=` after the names");
                self.skip_stmt();
                return self.stmt_error();
            }
            v::Tuple::new(self.since(start), items)
        } else {
            lhs
        };
        match self.peek().clone() {
            // `x: T = e` needs a name before the `:`; anything else (often
            // a misspelled keyword, as in `iff x:`) is a stray `:`.
            T::Colon if !matches!(lhs.kind, Kind::Name | Kind::Hole) => {
                let e = v::ExprStmt::new(lhs.span, lhs);
                self.line_end_or_skip(e)
            }
            T::Assign | T::Colon => {
                let Some(target) = self.bind_target(&lhs) else {
                    self.skip_stmt();
                    return self.stmt_error();
                };
                let ty = if self.eat(&T::Colon) {
                    match self.type_expr() {
                        Ok(t) => Some(t),
                        Err(Recover) => {
                            self.skip_stmt();
                            let value = self.error_expr(lhs.span.start);
                            return self.let_node(target, None, value, None);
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
                    let value = self.error_expr(lhs.span.start);
                    return self.let_node(target, ty, value, None);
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
                                None => return self.let_node(target, ty, value, None),
                            }
                        } else {
                            None
                        };
                        if except.is_some() {
                            // The block has consumed its own line end.
                            self.let_node(target, ty, value, except)
                        } else {
                            let l = self.let_node(target, ty, value, None);
                            self.line_end_or_skip(l)
                        }
                    }
                    Err(Recover) => {
                        self.skip_stmt();
                        let value = self.error_expr(at);
                        self.let_node(target, ty, value, None)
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
                self.stmt_error()
            }
            _ => {
                let e = v::ExprStmt::new(lhs.span, lhs);
                self.line_end_or_skip(e)
            }
        }
    }

    pub(crate) fn bind_target(&mut self, lhs: &Node) -> Option<Node> {
        match lhs.kind {
            Kind::Name if &*lhs.text == "_" => Some(Node::leaf(Kind::Discard, "", lhs.span)),
            Kind::Name | Kind::Hole => Some(lhs.clone()),
            Kind::ErrorExpr => None,
            Kind::Tuple => {
                let mut targets = Vec::new();
                for item in lhs.children.iter() {
                    match item.kind {
                        Kind::Name if &*item.text == "_" => {
                            targets.push(Node::leaf(Kind::Discard, "", item.span))
                        }
                        Kind::Name => targets.push(item.clone()),
                        _ => {
                            self.error_at(
                                item.span,
                                "a tuple can only be taken apart into names and `_`",
                            );
                            return None;
                        }
                    }
                }
                Some(v::Targets::new(lhs.span, targets))
            }
            Kind::Attr => {
                let (base, name) = (&lhs.children[0], &lhs.children[1]);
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
                    name.text
                ));
                if !self.line_has_lexer_error() {
                    self.diags.push(d);
                }
                None
            }
            Kind::Index => {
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
    pub(crate) fn cond_block(&mut self, start: usize, context: &str) -> Node {
        let cond_at = self.span().start;
        let cond = match self.header_expr() {
            Ok(e) if self.at(&T::Assign) => {
                let span = self.span();
                self.error_at(span, "use `==` to compare values; `=` binds a name");
                if self.skip_to_colon_on_line() {
                    // The half before `=` isn't the intended condition; keep
                    // it as an error node so the checker says nothing more.
                    Node::leaf(Kind::ErrorExpr, "", e.span)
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
            Node::leaf(Kind::ErrorExpr, "", cond.span)
        } else {
            cond
        };
        let body = match colon {
            Ok(_) => self.block(context),
            Err(Recover) => return self.failed_branch(start),
        };
        v::Branch::new(self.since(start), cond, body)
    }

    /// A branch whose header could not be parsed: skip it and stand in a
    /// body that later stages treat as unknown.
    pub(crate) fn failed_branch(&mut self, start: usize) -> Node {
        let at = self.prev_end;
        self.skip_stmt();
        let span = self.sp(start, at);
        let body = v::Block::new(span, vec![Node::leaf(Kind::StmtError, "", span)]);
        v::Branch::new(span, Node::leaf(Kind::ErrorExpr, "", span), body)
    }

    pub(crate) fn if_stmt(&mut self) -> Node {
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
                Err(Recover) => self.failed_branch(self.prev_end).children[1].clone(),
            });
        }
        v::If::new(self.sp(start, self.prev_end), branches, else_body)
    }
}
