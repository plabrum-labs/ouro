use crate::driver::span::Span;
use ouro_syntax::{view as v, Kind, Node};

use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{DeclDraft, PResult, Parser, Recover};

const DECL_WORDS: &[&str] = &[
    "record", "enum", "type", "contract", "module", "macro", "private",
];

impl Parser<'_> {
    /// `macro name(` at the start of a line. The built-in macros are named
    /// after keywords (`and`, `or`, `elif`).
    pub(crate) fn at_macro_decl(&self) -> bool {
        matches!(self.peek_nth(1), T::Name(_) | T::And | T::Or | T::Elif)
            && matches!(self.peek_nth(2), T::LParen | T::LBracket)
    }

    pub(crate) fn macro_decl(&mut self) -> Option<DeclDraft> {
        let keyword = match self.peek_nth(1) {
            T::And => "and",
            T::Or => "or",
            T::Elif => "elif",
            _ => "",
        };
        if !keyword.is_empty() {
            self.tokens[self.pos + 1].kind = T::Name(keyword.into());
        }
        self.def(Kind::Macro, false)
    }

    /// Two names at the start of a line: a macro use (or one of the
    /// compiler's own forms).
    pub(crate) fn at_macro_use(&self) -> bool {
        matches!(self.peek_nth(1), T::Name(_))
            && (matches!(
                self.peek_nth(2),
                T::LParen | T::Dot | T::Colon | T::Arrow | T::Newline | T::Eof
            ) || matches!(self.peek_nth(2), T::Name(w) if w == "on"))
    }

    /// The `x` of `on x`: a name, or a dotted path to one.
    pub(crate) fn on_target(&mut self) -> PResult<Node> {
        let T::Name(n) = self.peek().clone() else {
            return Err(self.expected("a name after `on`"));
        };
        let t = self.bump();
        let mut e = Node::leaf(Kind::Name, &n, t.span);
        while self.at(&T::Dot) {
            self.bump();
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a name after `.`"));
            };
            let t = self.bump();
            e = v::Attr::new(e.span.to(t.span), e, Node::leaf(Kind::Name, &n, t.span));
        }
        Ok(e)
    }

    /// `quote:` and an expression; a block is only the `quote name:` statement.
    pub(crate) fn quote(&mut self) -> PResult<Node> {
        let kw = self.bump();
        self.bump();
        if self.at(&T::Newline) && self.peek_nth(1) == &T::Indent {
            self.error_at(
                kw.span,
                "a quote with a block is a statement: write `quote name:` and the block, then use `name`",
            );
        }
        self.quote_after(kw)
    }

    /// `quote name:` and an indented block: the statement form of
    /// `name = quote:`, parsed to the same `let`.
    pub(crate) fn quote_stmt(&mut self) -> Node {
        let kw = self.bump();
        let name = self.bump();
        self.bump();
        let T::Name(n) = &name.kind else {
            unreachable!("checked by at_quote_stmt")
        };
        let target = Node::leaf(Kind::Name, n, name.span);
        if !(self.at(&T::Newline) && self.peek_nth(1) == &T::Indent) {
            let _ = self.expected("an indented block after `quote name:`");
            self.skip_stmt();
            return self.stmt_error();
        }
        match self.quote_after(kw) {
            Ok(q) => v::Let::new(q.span, target, None, q, None),
            Err(Recover) => {
                self.skip_stmt();
                self.stmt_error()
            }
        }
    }

    /// `quote name:` at the start of a statement.
    pub(crate) fn at_quote_stmt(&self) -> bool {
        matches!(self.peek_nth(1), T::Name(_)) && self.peek_nth(2) == &T::Colon && !self.in_header
    }

    fn quote_after(&mut self, kw: crate::pipeline::lexer::Token) -> PResult<Node> {
        self.quotes.push(Vec::new());
        let body = self.quote_body();
        let holes = self.quotes.pop().unwrap_or_default();
        let mut body = body?;
        let span = Span::new(self.file, kw.span.start, self.prev_end.max(kw.span.end));
        if matches!(body.kind, Kind::Stmts | Kind::Decls) {
            body.span = span;
        }
        let kw = Some(Node::leaf(Kind::Keyword, "quote", kw.span));
        Ok(v::Quote::new(span, kw, body, holes))
    }

    /// The body of a quote; a `stmts` or `decls` body gets the quote's span.
    fn quote_body(&mut self) -> PResult<Node> {
        if !(self.at(&T::Newline) && self.peek_nth(1) == &T::Indent) {
            if self.keyword_arg_ahead() {
                return self.quote_arg();
            }
            return self.expr();
        }
        if matches!(self.peek_nth(2), T::Name(w) if w == "case") {
            self.bump();
            self.bump();
            let arm = self.arm();
            if self.at(&T::Dedent) {
                self.bump();
            }
            self.line_ended = true;
            return Ok(arm);
        }
        let decls_next = match self.peek_nth(2) {
            T::Def => true,
            T::Name(w) => {
                (DECL_WORDS.contains(&w.as_str())
                    && matches!(self.peek_nth(3), T::Name(_) | T::LBrace | T::Def))
                    || matches!(self.peek_nth(3), T::Name(_))
            }
            T::LBrace => self.hole_line_starts_decls(),
            _ => false,
        };
        let body = if decls_next {
            self.bump();
            self.bump();
            let mut items = Vec::new();
            loop {
                match self.peek() {
                    T::Dedent => {
                        self.bump();
                        break;
                    }
                    T::Newline => {
                        self.bump();
                    }
                    T::Eof => break,
                    _ => {
                        if !self.quote_item(&mut items) {
                            break;
                        }
                    }
                }
            }
            v::Decls::new(self.span(), items)
        } else {
            let block = self.block("after `quote:`");
            v::Stmts::new(block.span, block.children.to_vec())
        };
        self.line_ended = true;
        Ok(body)
    }

    /// A quote block that opens with `{n} = v` or `{n}: T` (a constant or a
    /// field named by a hole) holds declarations; a lone `{x}` line first
    /// is a statement.
    fn hole_line_starts_decls(&self) -> bool {
        matches!(
            self.after_hole_from(self.pos + 2),
            Some(T::Assign | T::Colon)
        )
    }

    /// One item of a quote's declarations: a declaration, a field or a
    /// hole. `false` when nothing more can be read.
    fn quote_item(&mut self, items: &mut Vec<Node>) -> bool {
        if self.at(&T::LBrace) {
            let named = self.after_hole().cloned();
            return match named {
                Some(T::Assign) => {
                    if let Some(d) = self.hole_value() {
                        items.push(d.finish());
                    }
                    true
                }
                Some(T::Colon) => {
                    if let Some(f) = self.field(None) {
                        items.push(f);
                    }
                    true
                }
                _ => {
                    if let Some(d) = self.hole_decl() {
                        items.push(d.finish());
                    }
                    true
                }
            };
        }
        if matches!(self.peek(), T::Name(w) if w == "property") && self.named_next() {
            if let Some(d) = self.def(Kind::Property, true) {
                items.push(d.finish());
            }
            return true;
        }
        if matches!(self.peek(), T::Name(_)) && self.peek_nth(1) == &T::Colon {
            if let Some(f) = self.field(None) {
                items.push(f);
            }
            return true;
        }
        let mut decls = Vec::new();
        let mut imports = Vec::new();
        let more = self.top_item(&mut decls, &mut imports);
        for i in imports {
            self.error_at(i.span, "a `quote:` can't hold an import");
        }
        items.extend(decls);
        more
    }

    /// `{n} = value`: a top-level constant named by a hole.
    fn hole_value(&mut self) -> Option<DeclDraft> {
        let name = self.decl_name("a name")?;
        self.bump(); // `=`
        let value = match self.expr() {
            Ok(v) => v,
            Err(Recover) => {
                self.skip_stmt();
                return None;
            }
        };
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        let mut d = DeclDraft::new(Kind::Value, name.span, name);
        d.span = self.since(d.span.start);
        d.init = Some(value);
        Some(d)
    }

    /// `{x}` or `{..xs}` alone on a line, in a place for declarations.
    pub(crate) fn hole_decl(&mut self) -> Option<DeclDraft> {
        let (i, span) = self.hole().ok()?;
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        let name = Node::leaf(Kind::Name, &format!("{{{i}}}"), span);
        Some(DeclDraft::new(Kind::Hole, span, name))
    }

    fn keyword_arg_ahead(&self) -> bool {
        match self.peek() {
            T::Name(_) => self.peek_nth(1) == &T::Assign,
            T::LBrace => self.after_hole() == Some(&T::Assign),
            _ => false,
        }
    }

    /// The token after the `{...}` hole the parser is at, on the same line.
    pub(crate) fn after_hole(&self) -> Option<&T> {
        self.after_hole_from(self.pos)
    }

    fn after_hole_from(&self, from: usize) -> Option<&T> {
        let mut depth = 0usize;
        for (i, t) in self.tokens[from..].iter().enumerate() {
            match &t.kind {
                T::LBrace => depth += 1,
                T::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return self.tokens.get(from + i + 1).map(|t| &t.kind);
                    }
                }
                T::Newline | T::Eof => return None,
                _ => {}
            }
        }
        None
    }

    fn quote_arg(&mut self) -> PResult<Node> {
        let name = self.decl_name("a name").ok_or(Recover)?;
        self.expect(&T::Assign, "`=` after the argument's name")?;
        let value = self.expr()?;
        Ok(v::Arg::new(name.span.to(value.span), Some(name), value))
    }

    /// `{x}` or `{..xs}` in a quote: its number, and its span.
    pub(crate) fn hole(&mut self) -> PResult<(usize, Span)> {
        let open = self.bump();
        let splice = self.at(&T::Dot) && self.peek_nth(1) == &T::Dot;
        if splice {
            self.bump();
            self.bump();
        }
        let expr = self.nested(|p| p.expr())?;
        self.expect(&T::RBrace, "`}` after the hole")?;
        let span = self.since(open.span.start);
        let holes = self.quotes.last_mut().expect("in a quote");
        let splice = splice.then(|| Node::leaf(Kind::Splice, "", span));
        holes.push(v::QuoteHole::new(span, splice, expr));
        Ok((holes.len() - 1, span))
    }

    /// A use's block: statements, and `def`s that go in `members`.
    pub(crate) fn use_block(&mut self, decl: &mut DeclDraft, context: &str) {
        if !(self.at(&T::Newline) && self.peek_nth(1) == &T::Indent) {
            decl.body = Some(self.block(context));
            return;
        }
        let start = self.prev_end;
        self.bump();
        self.bump();
        let mut stmts: Vec<Node> = Vec::new();
        loop {
            match self.peek() {
                T::Dedent => {
                    self.bump();
                    break;
                }
                T::Eof => break,
                T::Newline => {
                    self.bump();
                }
                T::Indent => self.orphan_lines(&mut stmts),
                T::Def => {
                    if let Some(d) = self.def(Kind::Def, false) {
                        decl.members.push(d.finish());
                    }
                }
                _ => {
                    let after_error = stmts.last().is_some_and(|s| s.kind == Kind::StmtError);
                    stmts.push(self.stmt(after_error));
                }
            }
        }
        let span = match (stmts.first(), stmts.last()) {
            (Some(a), Some(b)) => a.span.to(b.span),
            _ => Span::point(self.file, start),
        };
        decl.body = Some(v::Block::new(span, stmts));
    }

    /// `quote:` starts a quote, unless it ends a header or is the
    /// annotation of a binding (`quote: str = "hi"`).
    pub(crate) fn at_quote(&self) -> bool {
        if self.peek_nth(1) != &T::Colon || self.in_header {
            return false;
        }
        let starts_line = self.pos == 0
            || matches!(
                self.tokens[self.pos - 1].kind,
                T::Newline | T::Indent | T::Dedent
            );
        let mut depth = 0usize;
        for t in &self.tokens[self.pos + 2..] {
            match &t.kind {
                T::LParen | T::LBracket | T::LBrace => depth += 1,
                T::RParen | T::RBracket | T::RBrace => depth = depth.saturating_sub(1),
                T::Assign if depth == 0 && starts_line => return false,
                T::Newline | T::Indent | T::Eof => return true,
                _ => {}
            }
        }
        true
    }

    /// An expression that a `:` ends: an `if` condition, a `match` subject,
    /// a guard. There `quote` followed by `:` is a name.
    pub(crate) fn header_expr(&mut self) -> PResult<Node> {
        let outer = std::mem::replace(&mut self.in_header, true);
        let e = self.expr();
        self.in_header = outer;
        e
    }
}
