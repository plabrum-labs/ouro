//! The formatter: syntax tree + comment side table → canonical source.
//!
//! One style, no options (Black/Ruff-like, adapted to Ouro):
//!
//! - 4-space indentation, lines at most 88 columns where possible. A
//!   bracketed construct (arguments, a list, a tuple) that doesn't fit
//!   breaks with one item per line and a trailing comma; a comprehension
//!   that doesn't fit puts its element and each `for`/`if` clause on its own
//!   line; a broken parenthesized expression puts its content on its own
//!   lines and breaks before binary operators. Outside brackets a
//!   line can't break, so parentheses are never added or removed.
//! - Inside brackets, a chain of two or more method calls that doesn't fit
//!   puts each `.name(args)` on its own line, at the indent of the chain's
//!   head; each argument list still fits or breaks on its own.
//! - Exactly two blank lines between top-level declarations, except that
//!   adjacent one-line declarations (`type`, `record R(Base)`) keep zero, one or
//!   two as written; inside a body (statements, or a record's members) at
//!   most one blank line (kept where the source had one or more), and
//!   always one around a record's methods and properties.
//! - Strings use `"` unless that needs more escaped quotes than `'`;
//!   f-strings are kept exactly as written.
//!
//! **Comments.** The parser keeps comments in a side table. Each one is
//! placed by position as the tree is printed in source order:
//!
//! - an end-of-line comment stays at the end of the line holding the code
//!   just before it (it is attached after the innermost node that encloses
//!   it, so it only breaks the brackets it is written inside);
//! - an own-line comment before a statement, declaration, argument,
//!   parameter, operator or closing bracket is printed on its own line just
//!   before it;
//! - an own-line comment after the last statement of a block stays in that
//!   block if it is indented more than the block's header (as in Ruff);
//!   otherwise it belongs to whatever comes next.
//!
//! Comment text is kept exactly as written. No comment is ever dropped.

pub(crate) mod doc;

use crate::constructs::imports::Import;
use crate::constructs::operators::{BinOp, UnaryOp};
pub(crate) use crate::constructs::strings::fmt::string;
use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::parser;
use crate::pipeline::tree::{bool_value, head_word, unary_op, v, Kind, Node, View};
use doc::{group, text, Doc};

/// Diagnostics explaining why a file can't be formatted.
pub type Diagnostics = Vec<Diagnostic>;

/// The maximum line width the formatter aims for.
pub const LINE_WIDTH: usize = 88;

/// Format one file. Refuses (returning the syntax errors) if it doesn't
/// parse. Diagnostic spans use `FileId(0)`: render them with a
/// [`crate::driver::span::SourceMap`] whose first file is this source.
pub fn format_source(src: &str) -> Result<String, Diagnostics> {
    crate::driver::stack::with_large_stack(|| format_here(src))
}

fn format_here(src: &str) -> Result<String, Diagnostics> {
    let parsed = parser::parse(FileId(0), src);
    if parsed.diagnostics.iter().any(Diagnostic::is_error) {
        return Err(parsed.diagnostics);
    }
    let comments = parsed
        .comments
        .iter()
        .map(|c| Comment {
            text: c.text.clone(),
            start: c.span.start,
            end: c.span.end,
            own_line: src[line_start(src, c.span.start)..c.span.start]
                .chars()
                .all(char::is_whitespace),
            col: column(src, c.span.start),
        })
        .collect();
    let mut f = Formatter {
        src,
        comments,
        next: 0,
        depth: 0,
        last_end: 0,
        quote_holes: Vec::new(),
    };
    let doc = f.module(&parsed.imports, &parsed.tree);
    debug_assert_eq!(f.next, f.comments.len(), "a comment was dropped");
    Ok(doc::print(&doc, LINE_WIDTH))
}

pub(crate) struct Comment {
    text: String,
    pub(crate) start: usize,
    end: usize,
    /// Only whitespace precedes it on its line.
    pub(crate) own_line: bool,
    pub(crate) col: usize,
}

pub(crate) fn line_start(src: &str, pos: usize) -> usize {
    src[..pos].rfind('\n').map_or(0, |i| i + 1)
}

/// Indentation width at `pos`, counting a tab as four columns like the lexer.
pub(crate) fn column(src: &str, pos: usize) -> usize {
    src[line_start(src, pos)..pos]
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Number of blank lines strictly between the line holding `from` and the
/// line holding `to`.
pub(crate) fn blank_lines(src: &str, from: usize, to: usize) -> usize {
    if from >= to {
        return 0;
    }
    let between: Vec<&str> = src[from..to].split('\n').collect();
    if between.len() < 3 {
        return 0;
    }
    between[1..between.len() - 1]
        .iter()
        .filter(|l| l.trim().is_empty())
        .count()
}

#[derive(Clone, Copy, PartialEq)]
enum Top {
    Start,
    /// A declaration; `true` for a one-line one (`type`, `record R(Base)`).
    Decl(bool),
    Comment,
}

fn one_line(d: v::DeclParts) -> bool {
    matches!(d.kind(), Kind::Type | Kind::Value)
        || (d.kind() == Kind::Record && d.value().is_some() && d.members().items().next().is_none())
        || (d.kind() == Kind::Use && d.body().is_none())
}

/// A top-level item: imports and declarations interleave in source order.
enum Item<'m> {
    Import(&'m Import),
    Decl(v::DeclParts<'m>),
}

impl Item<'_> {
    fn start(&self) -> usize {
        match self {
            Item::Import(i) => i.span.start,
            Item::Decl(d) => d.span().start,
        }
    }
    fn one_line(&self) -> bool {
        match self {
            Item::Import(_) => true,
            Item::Decl(d) => one_line(*d),
        }
    }
}

pub(crate) struct Formatter<'a> {
    pub(crate) src: &'a str,
    comments: Vec<Comment>,
    /// The first comment not printed yet.
    next: usize,
    /// How many brackets the current position is inside.
    pub(crate) depth: usize,
    /// End of the last statement, header or comment printed.
    pub(crate) last_end: usize,
    /// The hole spans of each `quote:` being printed, innermost last.
    /// The `QuoteHole` nodes of each `quote:` being printed, innermost last.
    pub(crate) quote_holes: Vec<Vec<Node>>,
}

impl<'a> Formatter<'a> {
    pub(crate) fn slice(&self, span: Span) -> &'a str {
        &self.src[span.start..span.end]
    }

    pub(crate) fn peek(&self) -> Option<&Comment> {
        self.comments.get(self.next)
    }

    /// Take the next comment, recording it as printed.
    pub(crate) fn take(&mut self) -> String {
        let c = &self.comments[self.next];
        self.next += 1;
        self.last_end = c.end;
        c.text.clone()
    }

    /// The offset of `word` in `from..to`, skipping comments; `from` if not
    /// found (it always is in a tree that parsed).
    pub(crate) fn find(&self, from: usize, to: usize, word: &str) -> usize {
        let bytes = self.src.as_bytes();
        let is_ident = |b: u8| b == b'_' || b.is_ascii_alphanumeric();
        let alpha = word.as_bytes()[0].is_ascii_alphabetic();
        let mut i = from;
        while i < to {
            if bytes[i] == b'#' {
                while i < to && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if self.src[i..].starts_with(word) {
                let before_ok = !alpha || i == 0 || !is_ident(bytes[i - 1]);
                let after = i + word.len();
                let after_ok = !alpha || after >= bytes.len() || !is_ident(bytes[after]);
                if before_ok && after_ok {
                    return i;
                }
            }
            i += 1;
        }
        from
    }

    // ----- comment placement --------------------------------------------

    /// After a child node ending at `end`, inside a parent ending at
    /// `parent_end`: attach an end-of-line comment that directly follows the
    /// child (only `,` or `:` between) and lies inside the parent.
    pub(crate) fn trailing_eol(&mut self, end: usize, parent_end: usize, out: &mut Vec<Doc>) {
        while let Some(c) = self.peek() {
            if c.own_line || c.start < end || c.start >= parent_end {
                return;
            }
            let between = &self.src[end..c.start];
            if !between
                .chars()
                .all(|ch| ch.is_whitespace() || ch == ',' || ch == ':')
            {
                return;
            }
            let t = self.take();
            out.push(Doc::LineSuffix(t));
        }
    }

    /// End-of-line comments before `pos`, as line suffixes.
    pub(crate) fn eol_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
        while let Some(c) = self.peek() {
            if c.own_line || c.start >= pos {
                return;
            }
            let t = self.take();
            out.push(Doc::LineSuffix(t));
        }
    }

    /// Every comment before `pos`: own-line ones on their own lines,
    /// end-of-line ones at the end of the current line.
    pub(crate) fn all_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
        while let Some(c) = self.peek() {
            if c.start >= pos {
                return;
            }
            let own = c.own_line;
            let t = self.take();
            out.push(if own {
                Doc::Comment(t)
            } else {
                Doc::LineSuffix(t)
            });
        }
    }

    /// End-of-line comments on the line where a statement ends.
    pub(crate) fn stmt_eol(&mut self, end: usize, out: &mut Vec<Doc>) {
        while let Some(c) = self.peek() {
            if c.own_line || c.start < end || self.src[end..c.start].contains('\n') {
                return;
            }
            let t = self.take();
            out.push(Doc::LineSuffix(t));
        }
    }

    /// Comments before a statement at `pos` in a block, each on its own
    /// line (inside an `Indent`, each item starts with a `HardLine`).
    pub(crate) fn leading(&mut self, pos: usize, out: &mut Vec<Doc>, first: &mut bool) {
        while let Some(c) = self.peek() {
            if c.start >= pos {
                return;
            }
            if !*first && blank_lines(self.src, self.last_end, c.start) > 0 {
                out.push(Doc::HardLine);
            }
            *first = false;
            out.push(Doc::HardLine);
            let t = self.take();
            out.push(text(t));
        }
    }

    // ----- declarations and statements ----------------------------------

    fn module(&mut self, imports: &[Import], decls: &[Node]) -> Doc {
        let mut out = Vec::new();
        let mut prev = Top::Start;
        let separate = |out: &mut Vec<Doc>, blanks: usize| {
            out.push(Doc::HardLine);
            out.extend((0..blanks).map(|_| Doc::HardLine));
        };
        let mut items: Vec<Item> = imports
            .iter()
            .map(Item::Import)
            .chain(decls.iter().map(|d| Item::Decl(v::DeclParts(d))))
            .collect();
        items.sort_by_key(Item::start);
        for (i, d) in items.iter().enumerate() {
            let d_start = d.start();
            while let Some(c) = self.peek() {
                if c.start >= d_start {
                    break;
                }
                match prev {
                    Top::Start => {}
                    Top::Decl(_) => separate(&mut out, 2),
                    Top::Comment => {
                        let n = blank_lines(self.src, self.last_end, c.start).min(2);
                        separate(&mut out, n);
                    }
                }
                let t = self.take();
                out.push(text(t));
                prev = Top::Comment;
            }
            match prev {
                Top::Start => {}
                Top::Decl(true) if d.one_line() => {
                    let n = blank_lines(self.src, self.last_end, d_start).min(2);
                    separate(&mut out, n);
                }
                Top::Decl(_) => separate(&mut out, 2),
                Top::Comment => {
                    let n = blank_lines(self.src, self.last_end, d_start);
                    // Imports keep the blank lines they were written with.
                    let n = if matches!(d, Item::Import(_)) {
                        n.min(2)
                    } else if n == 0 {
                        0
                    } else {
                        2
                    };
                    separate(&mut out, n);
                }
            }
            let limit = items.get(i + 1).map_or(self.src.len(), Item::start);
            out.push(match d {
                Item::Import(imp) => self.import(imp),
                Item::Decl(d) => self.decl(*d, limit),
            });
            prev = Top::Decl(d.one_line());
        }
        while self.peek().is_some() {
            let start = self.peek().unwrap().start;
            match prev {
                Top::Start => {}
                Top::Decl(_) => separate(&mut out, 2),
                Top::Comment => {
                    let n = blank_lines(self.src, self.last_end, start).min(2);
                    separate(&mut out, n);
                }
            }
            let t = self.take();
            out.push(text(t));
            prev = Top::Comment;
        }
        if prev != Top::Start {
            out.push(Doc::HardLine);
        }
        Doc::Concat(out)
    }

    pub(crate) fn decl(&mut self, d: v::DeclParts, limit: usize) -> Doc {
        if d.kind() == Kind::Hole {
            let mut out = vec![self.hole(hole_index(&d.0.text))];
            self.last_end = d.span().end;
            self.stmt_eol(d.span().end, &mut out);
            return Doc::Concat(out);
        }
        let has_body = match d.kind() {
            Kind::Type => d.value().is_some(),
            Kind::Value => d.init().is_some(),
            _ => true,
        };
        if d.broken().is_some() || !has_body {
            // Unreachable for a file that parsed; keep it as written.
            self.last_end = d.span().end;
            return text(self.slice(d.span()).trim_end());
        }
        let mut inner = self.decl_inner(d, limit);
        if d.external().is_some() {
            inner = Doc::Concat(vec![text("extern "), inner]);
        }
        if d.private().is_some() {
            Doc::Concat(vec![text("private "), inner])
        } else {
            inner
        }
    }

    fn decl_inner(&mut self, d: v::DeclParts, limit: usize) -> Doc {
        match d.kind() {
            Kind::Record | Kind::Contract | Kind::Module | Kind::Impl => {
                return self.record(d, limit)
            }
            Kind::Enum => return self.enum_decl(d, limit),
            Kind::Type => {
                let value = d.value().unwrap();
                let name = self.name_text(d.name());
                let mut out = vec![
                    text(head_word(d.kind())),
                    text(" "),
                    name,
                    text(" = "),
                    self.type_expr(value),
                ];
                self.last_end = d.span().end;
                self.stmt_eol(d.span().end, &mut out);
                return Doc::Concat(out);
            }
            Kind::Value => {
                let mut out = vec![self.name_text(d.name())];
                if let Some(ty) = d.ret() {
                    out.push(text(": "));
                    out.push(self.type_expr(ty));
                }
                out.push(text(" = "));
                out.push(self.expr(d.init().unwrap(), d.span().end));
                self.last_end = d.span().end;
                self.stmt_eol(d.span().end, &mut out);
                return Doc::Concat(out);
            }
            Kind::Use => return self.form(d, limit),
            _ => {}
        }
        let name = self.name_text(d.name());
        let mut out = vec![text(head_word(d.kind())), text(" "), name];
        out.push(self.type_params(d));
        let params = crate::pipeline::tree::params(d).unwrap_or_default();
        let header_end = d.ret().map_or(d.name().span().end, |r| r.span().start);
        let after_params = params.last().map_or(d.name().span().end, |p| p.span().end);
        let close = self.find(after_params, header_end.max(after_params), ")");
        out.push(self.list(
            "(",
            ")",
            &params,
            close,
            close + 1,
            true,
            |p| p.span(),
            |f, p| f.param(*p),
        ));
        if let Some(ret) = d.ret() {
            out.push(text(" -> "));
            out.push(self.type_expr(ret));
            self.last_end = ret.span().end;
        }
        if let Some(lends) = d.lends() {
            out.push(text(" lends"));
            self.last_end = lends.span().end;
        }
        if let Some(raises) = d.raises() {
            out.push(text(" raises "));
            for (i, t) in raises.types().enumerate() {
                if i > 0 {
                    out.push(text(" | "));
                }
                out.push(self.type_expr(t));
            }
            self.last_end = raises.span().end;
        }
        if d.stub().is_some() {
            out.push(text(": ..."));
        }
        let Some(body) = d.body() else {
            // A required hook in a contract: the signature alone.
            self.last_end = d.span().end;
            self.stmt_eol(d.span().end, &mut out);
            return Doc::Concat(out);
        };
        out.push(text(":"));
        self.body(body, column(self.src, d.span().start), limit, &mut out);
        Doc::Concat(out)
    }

    /// `[T, U: Eq]` after a declaration's name; nothing if it has none. A
    /// comment inside the brackets is kept by writing them as they are.
    pub(crate) fn type_params(&mut self, d: v::DeclParts) -> Doc {
        let tparams: Vec<v::Tparam> = d.tparams().items().collect();
        let (Some(first), Some(last)) = (tparams.first(), tparams.last()) else {
            return Doc::Concat(Vec::new());
        };
        let span = first.span().to(last.span());
        let open = self.find(d.name().span().end, span.start, "[");
        let close = self.find(span.end, d.span().end, "]");
        let whole = Span {
            start: open,
            end: close + 1,
            ..span
        };
        if self.has_comment_in(whole) {
            return self.raw(whole);
        }
        let parts: Vec<String> = tparams
            .iter()
            .map(|p| match p.bound() {
                Some(b) => format!("{}: {}", p.name(), self.type_text(b)),
                None => p.name().to_string(),
            })
            .collect();
        text(format!("[{}]", parts.join(", ")))
    }

    pub(crate) fn has_comment_in(&self, span: Span) -> bool {
        self.comments[self.next..]
            .iter()
            .take_while(|c| c.start < span.end)
            .any(|c| c.start >= span.start)
    }

    /// `span` as written, taking the comments inside it.
    pub(crate) fn raw(&mut self, span: Span) -> Doc {
        while self.peek().is_some_and(|c| c.start < span.end) {
            self.take();
        }
        self.last_end = span.end;
        text(self.slice(span))
    }

    /// Own-line comments after the last item of a body, indented deeper than
    /// the header at `header_col`, stay at the end of the body.
    pub(crate) fn trailing_block_comments(
        &mut self,
        header_col: usize,
        limit: usize,
        items: &mut Vec<Doc>,
    ) {
        while let Some(c) = self.peek() {
            if !c.own_line || c.start >= limit || c.col <= header_col {
                break;
            }
            if blank_lines(self.src, self.last_end, c.start) > 0 {
                items.push(Doc::HardLine);
            }
            items.push(Doc::HardLine);
            let t = self.take();
            items.push(text(t));
        }
    }

    pub(crate) fn type_expr(&mut self, t: v::TypeExpr) -> Doc {
        text(self.type_text(t))
    }

    pub(crate) fn type_text(&self, t: v::TypeExpr) -> String {
        let all = |ts: &mut dyn Iterator<Item = v::TypeExpr>| -> Vec<String> {
            ts.map(|a| self.type_text(a)).collect()
        };
        match t {
            v::TypeExpr::TName(n) if n.args().len() == 0 => n.name().to_string(),
            v::TypeExpr::TName(n) => format!("{}[{}]", n.name(), all(&mut n.args()).join(", ")),
            v::TypeExpr::TNone(_) => "None".into(),
            v::TypeExpr::TUnion(u) => all(&mut u.members()).join(" | "),
            v::TypeExpr::TFn(f) => {
                let params = all(&mut f.params().items());
                let mut out = format!("fn({}) -> {}", params.join(", "), self.type_text(f.ret()));
                if f.lends().is_some() {
                    out += " lends";
                }
                if let Some(r) = f.raises() {
                    out += &format!(" raises {}", all(&mut r.types()).join(" | "));
                }
                out
            }
            v::TypeExpr::TParam(p) => format!(
                "{}: {}{}",
                p.name(),
                self.type_text(p.ty()),
                if p.default().is_some() { " = ..." } else { "" }
            ),
            v::TypeExpr::TParen(p) => format!("({})", self.type_text(p.inner())),
            v::TypeExpr::THole(h) => {
                match self
                    .quote_holes
                    .last()
                    .and_then(|hs| hs.get(hole_index(h.text())))
                {
                    Some(n) => {
                        let h = v::QuoteHole::of(n);
                        let open = if h.splice().is_some() { "{.." } else { "{" };
                        format!("{open}{}}}", self.slice(h.expr().span()))
                    }
                    None => self.slice(t.span()).to_string(),
                }
            }
            v::TypeExpr::TError(_) => self.slice(t.span()).to_string(),
        }
    }

    /// A block after its header's `:`. `header_col` is the header's
    /// column; `limit` is where the next thing after the block starts.
    pub(crate) fn body(
        &mut self,
        block: v::Block,
        header_col: usize,
        limit: usize,
        out: &mut Vec<Doc>,
    ) {
        let stmts: Vec<v::Stmt> = block.stmts().collect();
        self.body_stmts(&stmts, header_col, limit, out);
    }

    /// The statements of a block after its header's `:`.
    pub(crate) fn body_stmts(
        &mut self,
        stmts: &[v::Stmt],
        header_col: usize,
        limit: usize,
        out: &mut Vec<Doc>,
    ) {
        if let Some(first) = stmts.first() {
            self.eol_before(first.span().start, out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, &s) in stmts.iter().enumerate() {
            self.leading(s.span().start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, s.span().start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = stmts.get(i + 1).map_or(limit, |n| n.span().start);
            items.push(self.stmt(s, next));
        }
        // Own-line comments after the last statement, indented deeper than
        // the header, stay at the end of this block.
        while let Some(c) = self.peek() {
            if !c.own_line || c.start >= limit || c.col <= header_col {
                break;
            }
            if blank_lines(self.src, self.last_end, c.start) > 0 {
                items.push(Doc::HardLine);
            }
            items.push(Doc::HardLine);
            let t = self.take();
            items.push(text(t));
        }
        out.push(Doc::Indent(items));
    }

    pub(crate) fn stmt(&mut self, s: v::Stmt, limit: usize) -> Doc {
        let end = s.span().end;
        let mut out = Vec::new();
        match s {
            v::Stmt::Yield(y) => {
                out.extend(self.yield_parts(y.target(), y.value(), end));
            }
            v::Stmt::With(w) => return self.with_stmt(s, w.call(), w.target(), w.body(), limit),
            v::Stmt::Let(l) => {
                if let Some(doc) = self.quote_stmt(l, end) {
                    self.last_end = end;
                    return doc;
                }
                out.push(text(self.target_text(l.target())));
                if let Some(ty) = l.ty() {
                    out.push(text(": "));
                    out.push(self.type_expr(ty));
                }
                out.push(text(" = "));
                let value = l.value();
                if let Some(ex) = l.except() {
                    out.push(self.expr(value, value.span().end));
                    self.last_end = value.span().end;
                    return self.except_clause(s, ex, out, limit);
                }
                out.push(self.expr(value, end));
            }
            v::Stmt::Return(r) => {
                out.push(text("return"));
                if let Some(v) = r.value() {
                    out.push(text(" "));
                    out.push(self.expr(v, end));
                }
            }
            v::Stmt::Raise(r) => {
                out.push(text("raise"));
                if let Some(v) = r.value() {
                    out.push(text(" "));
                    out.push(self.expr(v, end));
                }
            }
            v::Stmt::Try(t) => {
                return self.try_stmt(s, t.body(), &t.arms().collect::<Vec<_>>(), limit)
            }
            v::Stmt::Pass(_) => out.push(text("pass")),
            v::Stmt::ExprStmt(e) => out.push(self.expr(e.expr(), end)),
            v::Stmt::If(i) => {
                return self.if_stmt(s, &i.branches().collect::<Vec<_>>(), i.else_body(), limit)
            }
            v::Stmt::Match(m) => {
                return self.match_stmt(s, m.scrutinee(), &m.arms().collect::<Vec<_>>(), limit)
            }
            v::Stmt::StmtError(_) => out.push(text(self.slice(s.span()).trim_end())),
        }
        self.last_end = end;
        self.stmt_eol(end, &mut out);
        Doc::Concat(out)
    }

    /// Comments before an `elif` or `else`, at the `if`'s indentation.
    pub(crate) fn clause_leading(&mut self, pos: usize, out: &mut Vec<Doc>) {
        while let Some(c) = self.peek() {
            if c.start >= pos {
                return;
            }
            out.push(Doc::HardLine);
            let t = self.take();
            out.push(text(t));
        }
    }

    // ----- expressions --------------------------------------------------

    /// An expression that is a child of a node ending at `parent_end`.
    pub(crate) fn expr(&mut self, e: v::Expr, parent_end: usize) -> Doc {
        let mut out = Vec::new();
        if self.depth > 0 {
            self.all_before(e.span().start, &mut out);
        }
        out.push(self.expr_kind(e));
        self.trailing_eol(e.span().end, parent_end, &mut out);
        if out.len() == 1 {
            out.pop().unwrap()
        } else {
            Doc::Concat(out)
        }
    }

    fn expr_kind(&mut self, e: v::Expr) -> Doc {
        let end = e.span().end;
        match e {
            v::Expr::Int(_) | v::Expr::Float(_) => text(number(self.slice(e.span()))),
            v::Expr::Str(_) => text(string(self.slice(e.span()))),
            v::Expr::Fstr(_) => text(self.slice(e.span())),
            v::Expr::Bool(b) => text(if bool_value(b) { "True" } else { "False" }),
            v::Expr::NoneLit(_) => text("None"),
            v::Expr::Name(n) => text(n.text()),
            v::Expr::Call(c) => {
                if let Some(doc) = self.chain(e) {
                    return doc;
                }
                let func = self.expr(c.func(), end);
                let args: Vec<v::Arg> = c.args().collect();
                let args = self.list(
                    "(",
                    ")",
                    &args,
                    end - 1,
                    end,
                    true,
                    |a| a.span(),
                    |f, a| f.arg(*a),
                );
                Doc::Concat(vec![func, args])
            }
            v::Expr::Attr(a) => {
                let base = self.expr(a.base(), end);
                Doc::Concat(vec![base, text("."), self.name_text(a.name())])
            }
            v::Expr::Index(ix) => {
                let base = self.expr(ix.base(), end);
                let index = self.list(
                    "[",
                    "]",
                    &[ix.index()],
                    end - 1,
                    end,
                    false,
                    |i| i.span(),
                    |f, i| f.expr(*i, i.span().end),
                );
                Doc::Concat(vec![base, index])
            }
            v::Expr::Slice(sl) => {
                let mut parts = vec![self.expr(sl.base(), end), text("[")];
                if let Some(lo) = sl.lo() {
                    parts.push(self.expr(lo, lo.span().end));
                }
                parts.push(text(":"));
                if let Some(hi) = sl.hi() {
                    parts.push(self.expr(hi, hi.span().end));
                }
                parts.push(text("]"));
                Doc::Concat(parts)
            }
            v::Expr::Paren(p) => self.list(
                "(",
                ")",
                &[p.inner()],
                end - 1,
                end,
                false,
                |i| i.span(),
                |f, i| f.expr(*i, i.span().end),
            ),
            v::Expr::Unary(u) => {
                let op = match unary_op(u) {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "not ",
                    UnaryOp::Invert => "~",
                };
                Doc::Concat(vec![text(op), self.expr(u.operand(), end)])
            }
            v::Expr::Binary(_) => self.binary(e),
            v::Expr::Cond(c) => {
                let (then, cond, otherwise) = (c.then(), c.cond(), c.otherwise());
                let if_kw = self.find(then.span().end, cond.span().start, "if");
                let else_kw = self.find(cond.span().end, otherwise.span().start, "else");
                let mut out = vec![self.expr(then, end)];
                self.break_before(if_kw, &mut out);
                out.push(text("if "));
                out.push(self.expr(cond, end));
                self.break_before(else_kw, &mut out);
                out.push(text("else "));
                out.push(self.expr(otherwise, end));
                group(out)
            }
            v::Expr::List(l) => self.list(
                "[",
                "]",
                &l.items().collect::<Vec<_>>(),
                end - 1,
                end,
                true,
                |i| i.span(),
                |f, i| f.expr(*i, i.span().end),
            ),
            v::Expr::Spread(x) => group(vec![text("*"), self.expr(x.inner(), end)]),
            v::Expr::Tuple(t) => self.list(
                "(",
                ")",
                &t.items().collect::<Vec<_>>(),
                end - 1,
                end,
                true,
                |i| i.span(),
                |f, i| f.expr(*i, i.span().end),
            ),
            v::Expr::Comp(c) => self.comprehension(c.elem(), &c.clauses().collect::<Vec<_>>(), end),
            v::Expr::DictComp(c) => {
                self.comprehension_in(("{", "}"), c.elem(), &c.clauses().collect::<Vec<_>>(), end)
            }
            v::Expr::Dict(d) => self.list(
                "{",
                "}",
                &d.items().collect::<Vec<_>>(),
                end - 1,
                end,
                true,
                |i| i.span(),
                |f, i| f.pair(*i, i.span().end),
            ),
            v::Expr::Lambda(l) => {
                let params: Vec<String> = l
                    .params()
                    .items()
                    .map(|p| match p.ty() {
                        Some(t) => format!("{}: {}", p.name(), self.type_text(t)),
                        None => p.name(),
                    })
                    .collect();
                let mut head = format!("fn({})", params.join(", "));
                if let Some(r) = l.ret() {
                    head += &format!(" -> {}", self.type_text(r));
                }
                head += " => ";
                Doc::Concat(vec![text(head), self.expr(l.body(), end)])
            }
            v::Expr::Quote(q) => self.quote(q, end),
            v::Expr::Hole(h) => self.hole(hole_index(h.text())),
            v::Expr::ErrorExpr(_) => text(self.slice(e.span())),
        }
    }

    /// A place where a broken group starts a new line, just before the
    /// token at `pos`; outside brackets, a plain space.
    pub(crate) fn break_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
        self.break_with(Doc::Line, pos, out);
    }

    /// Like `break_before`, but with the given break kind: `Doc::SoftLine`
    /// gives nothing when the group is flat (used before a chain's `.`).
    /// Outside brackets it pushes nothing.
    pub(crate) fn soft_break_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
        if self.depth > 0 {
            self.break_with(Doc::SoftLine, pos, out);
        }
    }

    fn break_with(&mut self, kind: Doc, pos: usize, out: &mut Vec<Doc>) {
        if self.depth == 0 {
            out.push(text(" "));
            return;
        }
        self.eol_before(pos, out);
        out.push(kind);
        self.all_before(pos, out);
    }

    /// A bracketed list: `open`, the items, `close` (at offset
    /// `close_pos`; the owning node ends at `end`). Flat if it fits,
    /// otherwise one item per line, with a trailing comma if `commas`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn list<T>(
        &mut self,
        open: &'static str,
        close: &'static str,
        items: &[T],
        close_pos: usize,
        end: usize,
        commas: bool,
        span: impl Fn(&T) -> Span,
        item: impl Fn(&mut Self, &T) -> Doc,
    ) -> Doc {
        self.depth += 1;
        let mut inner = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let sp = span(it);
            if i > 0 && commas {
                inner.push(text(","));
            }
            self.eol_before(sp.start, &mut inner);
            inner.push(if i == 0 { Doc::SoftLine } else { Doc::Line });
            self.all_before(sp.start, &mut inner);
            inner.push(item(self, it));
            self.trailing_eol(sp.end, end, &mut inner);
        }
        if commas && !items.is_empty() {
            inner.push(Doc::IfBreak(","));
        }
        self.eol_before(close_pos, &mut inner);
        self.all_before(close_pos, &mut inner);
        self.depth -= 1;
        group(vec![
            text(open),
            Doc::Indent(inner),
            Doc::SoftLine,
            text(close),
        ])
    }
}

/// The number of a hole node: `{2}` is hole 2.
pub(crate) fn hole_index(text: &str) -> usize {
    text.parse().unwrap_or(0)
}

/// Precedence levels whose chains are flattened (left-associative ones).
pub(crate) fn level(op: BinOp) -> Option<u8> {
    Some(match op {
        BinOp::Or => 0,
        BinOp::And => 1,
        BinOp::BitOr => 2,
        BinOp::BitAnd => 3,
        BinOp::Add | BinOp::Sub => 4,
        BinOp::Mul | BinOp::Div | BinOp::FloorDiv | BinOp::Mod => 5,
        _ => return None,
    })
}

/// A number literal as written, with Ruff's normalizations: lowercase
/// prefix and exponent, uppercase hex digits.
pub(crate) fn number(lit: &str) -> String {
    // The smallest int, `-9223372036854775808`, is one literal with its sign.
    let (sign, lit) = match lit.strip_prefix('-') {
        Some(rest) => ("-", rest.trim_start()),
        None => ("", lit),
    };
    let lower = lit.to_ascii_lowercase();
    let body = if lower.starts_with("0x") {
        format!("0x{}", lit[2..].to_ascii_uppercase())
    } else if lower.starts_with("0o") || lower.starts_with("0b") {
        lower
    } else {
        lit.replace('E', "e")
    };
    format!("{sign}{body}")
}

#[cfg(test)]
pub(crate) mod tests;
