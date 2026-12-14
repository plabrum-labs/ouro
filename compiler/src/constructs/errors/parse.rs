use crate::driver::span::Span;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// An `except` that is neither after a binding nor in a `try`.
    pub(crate) fn stray_except(&mut self) -> Recover {
        let r = self.error_here("`except` can only follow a binding: `x = expr except: ...`");
        if let Some(d) = self.diags.pop() {
            self.diags.push(
                d.with_note(
                    "bind the value first (`x = expr except: ...`), then use `x` where you need it",
                )
                .with_note("or put the code that can fail in a `try:` block"),
            );
        }
        r
    }

    /// `raises E1 | E2`: the keyword is the current token.
    pub(crate) fn raises_clause(&mut self) -> PResult<Node> {
        let kw = self.bump();
        let ty = self.type_expr()?;
        let types = match ty.kind {
            Kind::TUnion => ty.children.to_vec(),
            _ => vec![ty],
        };
        Ok(v::Raises::new(self.since(kw.span.start), types))
    }

    pub(crate) fn raise_stmt(&mut self) -> Node {
        let kw = self.bump().span;
        if self.at_line_end() {
            self.eat(&T::Newline);
            return v::Raise::new(kw, None);
        }
        let at = self.span().start;
        match self.expr() {
            Ok(e) => {
                if self.at(&T::Reserved("from")) {
                    let span = self.span();
                    self.error_at(span, "`raise ... from` isn't supported");
                    if let Some(d) = self.diags.pop() {
                        self.diags
                            .push(d.with_note("put the cause in a field of the error"));
                    }
                    self.skip_stmt();
                    return v::Raise::new(kw, Some(e));
                }
                let r = v::Raise::new(kw, Some(e));
                self.line_end_or_skip(r)
            }
            Err(Recover) => {
                self.skip_stmt();
                v::Raise::new(kw, Some(self.error_expr(at)))
            }
        }
    }

    /// `try:` block, then one or more `except` arms.
    pub(crate) fn try_stmt(&mut self) -> Node {
        let try_tok = self.bump();
        if self.colon_or_missing("after `try`").is_err() {
            self.skip_stmt();
            return self.stmt_error();
        }
        let body = self.block("after `try`");
        let mut arms = Vec::new();
        while self.at(&T::Except) {
            arms.push(self.except_arm());
        }
        if arms.is_empty() {
            // A missing body has been reported; one mistake, one report.
            let body_missing = matches!(&body.children[..], [s] if s.kind == Kind::StmtError);
            if !body_missing {
                self.error_at(try_tok.span, "`try` needs at least one `except` clause");
            }
            return self.stmt_error();
        }
        if self.at(&T::Else) {
            let span = self.span();
            self.error_at(span, "`try` has no `else` in Ouro");
            if let Some(d) = self.diags.pop() {
                self.diags
                    .push(d.with_note("put that code at the end of the `try` block"));
            }
            self.skip_stmt();
        }
        let kw = Some(Node::leaf(Kind::Keyword, "try", try_tok.span));
        v::Try::new(try_tok.span, kw, body, arms)
    }

    /// `except [pattern [if guard]]:` and its body (a block, or one
    /// statement on the same line).
    pub(crate) fn except_arm(&mut self) -> Node {
        let start = self.bump().span.start;
        let failed = |p: &mut Self, pattern: Option<Node>| {
            let at = p.prev_end;
            p.skip_stmt();
            let span = p.sp(at, at);
            let body = v::Block::new(span, vec![Node::leaf(Kind::StmtError, "", span)]);
            v::ExceptArm::new(p.since(start), pattern, None, body)
        };
        let mut pattern = None;
        if !self.at(&T::Colon) && !self.at(&T::If) {
            match self.nested(|p| p.pattern()) {
                Ok(p) => pattern = Some(p),
                Err(Recover) => {
                    let at = self.prev_end;
                    if !self.skip_to_colon_on_line() {
                        let p = Node::leaf(Kind::PError, "", Span::point(self.file, at));
                        return failed(self, Some(p));
                    }
                    let span = self.sp(at, self.span().start);
                    pattern = Some(Node::leaf(Kind::PError, "", span));
                }
            }
        }
        let mut guard = None;
        if self.eat(&T::If) {
            let at = self.span().start;
            guard = Some(match self.header_expr() {
                Ok(e) => e,
                Err(Recover) => {
                    if self.skip_to_colon_on_line() {
                        self.error_expr(at)
                    } else {
                        return failed(self, pattern);
                    }
                }
            });
        }
        if self.colon_or_missing("after the `except` pattern").is_err() {
            return failed(self, pattern);
        }
        let body = if self.at(&T::Newline) {
            self.block("after `except`")
        } else {
            let stmt = self.stmt(false);
            v::Block::new(stmt.span, vec![stmt])
        };
        v::ExceptArm::new(self.since(start), pattern, guard, body)
    }

    /// `except [name]:` followed by an indented block, or by one simple
    /// statement on the same line. Consumes the line end. Reports and
    /// recovers (returning `None`) on a malformed clause.
    pub(crate) fn except_clause(&mut self) -> Option<Node> {
        let kw = self.bump();
        let binding = match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                Some(Node::leaf(Kind::Name, &n, t.span))
            }
            _ => None,
        };
        if !self.at(&T::Colon) {
            let _ = self.expected("`:` after `except`");
            self.skip_stmt();
            return None;
        }
        self.bump();
        let block = if self.at(&T::Newline) {
            self.block("after `except:`")
        } else {
            let stmt = self.stmt(false);
            v::Block::new(stmt.span, vec![stmt])
        };
        Some(v::Except::new(self.since(kw.span.start), binding, block))
    }
}
