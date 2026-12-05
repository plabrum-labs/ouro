//! The formatter: AST + comment side table → canonical source.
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

mod doc;

use crate::diag::Diagnostic;
use crate::span::{FileId, Span};
use crate::syntax::ast::*;
use crate::syntax::parser;
use doc::{group, text, Doc};

/// Diagnostics explaining why a file can't be formatted.
pub type Diagnostics = Vec<Diagnostic>;

/// The maximum line width the formatter aims for.
pub const LINE_WIDTH: usize = 88;

/// Format one file. Refuses (returning the syntax errors) if it doesn't
/// parse. Diagnostic spans use `FileId(0)`: render them with a
/// [`crate::span::SourceMap`] whose first file is this source.
pub fn format_source(src: &str) -> Result<String, Diagnostics> {
    crate::stack::with_large_stack(|| format_here(src))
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
    };
    let doc = f.module(&parsed.module);
    debug_assert_eq!(f.next, f.comments.len(), "a comment was dropped");
    Ok(doc::print(&doc, LINE_WIDTH))
}

struct Comment {
    text: String,
    start: usize,
    end: usize,
    /// Only whitespace precedes it on its line.
    own_line: bool,
    col: usize,
}

fn line_start(src: &str, pos: usize) -> usize {
    src[..pos].rfind('\n').map_or(0, |i| i + 1)
}

/// Indentation width at `pos`, counting a tab as four columns like the lexer.
fn column(src: &str, pos: usize) -> usize {
    src[line_start(src, pos)..pos]
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Number of blank lines strictly between the line holding `from` and the
/// line holding `to`.
fn blank_lines(src: &str, from: usize, to: usize) -> usize {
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

fn one_line(d: &Decl) -> bool {
    matches!(d.head, DeclHead::Type | DeclHead::Value)
        || (d.head == DeclHead::Record && d.value.is_some() && d.members.is_empty())
}

/// A top-level item: imports and declarations interleave in source order.
enum Item<'m> {
    Import(&'m Import),
    Decl(&'m Decl),
}

impl Item<'_> {
    fn start(&self) -> usize {
        match self {
            Item::Import(i) => i.span.start,
            Item::Decl(d) => d.span.start,
        }
    }
    fn one_line(&self) -> bool {
        match self {
            Item::Import(_) => true,
            Item::Decl(d) => one_line(d),
        }
    }
}

struct Formatter<'a> {
    src: &'a str,
    comments: Vec<Comment>,
    /// The first comment not printed yet.
    next: usize,
    /// How many brackets the current position is inside.
    depth: usize,
    /// End of the last statement, header or comment printed.
    last_end: usize,
}

impl<'a> Formatter<'a> {
    fn slice(&self, span: Span) -> &'a str {
        &self.src[span.start..span.end]
    }

    fn peek(&self) -> Option<&Comment> {
        self.comments.get(self.next)
    }

    /// Take the next comment, recording it as printed.
    fn take(&mut self) -> String {
        let c = &self.comments[self.next];
        self.next += 1;
        self.last_end = c.end;
        c.text.clone()
    }

    /// The offset of `word` in `from..to`, skipping comments; `from` if not
    /// found (it always is in a tree that parsed).
    fn find(&self, from: usize, to: usize, word: &str) -> usize {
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
    fn trailing_eol(&mut self, end: usize, parent_end: usize, out: &mut Vec<Doc>) {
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
    fn eol_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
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
    fn all_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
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
    fn stmt_eol(&mut self, end: usize, out: &mut Vec<Doc>) {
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
    fn leading(&mut self, pos: usize, out: &mut Vec<Doc>, first: &mut bool) {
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

    fn module(&mut self, m: &Module) -> Doc {
        let mut out = Vec::new();
        let mut prev = Top::Start;
        let separate = |out: &mut Vec<Doc>, blanks: usize| {
            out.push(Doc::HardLine);
            out.extend((0..blanks).map(|_| Doc::HardLine));
        };
        let mut items: Vec<Item> = m
            .imports
            .iter()
            .map(Item::Import)
            .chain(m.decls.iter().map(Item::Decl))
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
                Item::Decl(d) => self.decl(d, limit),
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

    /// `import a.b` or `from a.b import x, y`.
    fn import(&mut self, imp: &Import) -> Doc {
        let mut out = vec![match &imp.kind {
            ImportKind::Module(path) => text(format!("import {}", path.dotted())),
            ImportKind::From { path, names } => {
                // Flat if it fits; otherwise the parenthesized form, one name
                // per line with a trailing comma.
                let end = imp.span.end;
                self.depth += 1;
                let mut inner = Vec::new();
                for (i, n) in names.iter().enumerate() {
                    if i > 0 {
                        inner.push(text(","));
                    }
                    self.eol_before(n.span.start, &mut inner);
                    inner.push(if i == 0 { Doc::SoftLine } else { Doc::Line });
                    self.all_before(n.span.start, &mut inner);
                    inner.push(text(&n.name));
                    self.trailing_eol(n.span.end, end, &mut inner);
                }
                inner.push(Doc::IfBreak(","));
                self.eol_before(end, &mut inner);
                self.all_before(end, &mut inner);
                self.depth -= 1;
                group(vec![
                    text(format!("from {} import ", path.dotted())),
                    Doc::IfBreak("("),
                    Doc::Indent(inner),
                    Doc::SoftLine,
                    Doc::IfBreak(")"),
                ])
            }
        }];
        while self.peek().is_some_and(|c| c.start < imp.span.end) {
            self.take();
        }
        self.last_end = imp.span.end;
        self.stmt_eol(imp.span.end, &mut out);
        Doc::Concat(out)
    }

    fn decl(&mut self, d: &Decl, limit: usize) -> Doc {
        let has_body = match d.head {
            DeclHead::Def | DeclHead::Property => true,
            DeclHead::Type => d.value.is_some(),
            DeclHead::Value => d.init.is_some(),
            DeclHead::Record | DeclHead::Enum => true,
            DeclHead::Contract | DeclHead::Module => true,
            DeclHead::Posting => d.value.is_some(),
        };
        if d.header_error || !has_body {
            // Unreachable for a file that parsed; keep it as written.
            self.last_end = d.span.end;
            return text(self.slice(d.span).trim_end());
        }
        let inner = self.decl_inner(d, limit);
        if d.private.is_some() {
            Doc::Concat(vec![text("private "), inner])
        } else {
            inner
        }
    }

    fn decl_inner(&mut self, d: &Decl, limit: usize) -> Doc {
        match d.head {
            DeclHead::Record | DeclHead::Contract | DeclHead::Module | DeclHead::Posting => {
                return self.record(d, limit)
            }
            DeclHead::Enum => return self.enum_decl(d, limit),
            DeclHead::Type => {
                let value = d.value.as_ref().unwrap();
                let mut out = vec![
                    text(d.head.as_str()),
                    text(" "),
                    text(&d.name.name),
                    text(" = "),
                    self.type_expr(value),
                ];
                self.last_end = d.span.end;
                self.stmt_eol(d.span.end, &mut out);
                return Doc::Concat(out);
            }
            DeclHead::Value => {
                let mut out = vec![text(&d.name.name)];
                if let Some(ty) = &d.ret {
                    out.push(text(": "));
                    out.push(self.type_expr(ty));
                }
                out.push(text(" = "));
                out.push(self.expr(d.init.as_ref().unwrap(), d.span.end));
                self.last_end = d.span.end;
                self.stmt_eol(d.span.end, &mut out);
                return Doc::Concat(out);
            }
            DeclHead::Def | DeclHead::Property => {}
        }
        let mut out = vec![text(d.head.as_str()), text(" "), text(&d.name.name)];
        out.push(self.type_params(d));
        let params = d.params.as_deref().unwrap_or(&[]);
        let header_end = d.ret.as_ref().map_or(d.name.span.end, |r| r.span.start);
        let after_params = params.last().map_or(d.name.span.end, |p| p.span.end);
        let close = self.find(after_params, header_end.max(after_params), ")");
        out.push(self.list(
            "(",
            ")",
            params,
            close,
            close + 1,
            true,
            |p| p.span,
            |f, p| f.param(p),
        ));
        if let Some(ret) = &d.ret {
            out.push(text(" -> "));
            out.push(self.type_expr(ret));
            self.last_end = ret.span.end;
        }
        if let Some(raises) = &d.raises {
            out.push(text(" raises "));
            for (i, t) in raises.types.iter().enumerate() {
                if i > 0 {
                    out.push(text(" | "));
                }
                out.push(self.type_expr(t));
            }
            self.last_end = raises.span.end;
        }
        let Some(body) = d.body.as_ref() else {
            // A required hook in a contract: the signature alone.
            self.last_end = d.span.end;
            self.stmt_eol(d.span.end, &mut out);
            return Doc::Concat(out);
        };
        out.push(text(":"));
        self.body(body, column(self.src, d.span.start), limit, &mut out);
        Doc::Concat(out)
    }

    fn param(&mut self, p: &Param) -> Doc {
        match &p.ty {
            Some(ty) => Doc::Concat(vec![text(&p.name.name), text(": "), self.type_expr(ty)]),
            None => text(&p.name.name),
        }
    }

    /// `record Name implements Eq:` and its members, one per line.
    fn record(&mut self, d: &Decl, limit: usize) -> Doc {
        let mut out = vec![text(d.head.as_str()), text(" "), text(&d.name.name)];
        out.push(self.type_params(d));
        self.last_end = d.name.span.end;
        if let (DeclHead::Record, Some(base)) = (d.head, &d.value) {
            out.push(text("("));
            out.push(self.type_expr(base));
            out.push(text(")"));
            self.last_end = base.span.end;
        }
        if let Some(rel) = &d.relation {
            out.push(text(" implements "));
            out.push(self.type_expr(&rel.target));
            self.last_end = rel.span.end;
        }
        if d.head == DeclHead::Posting {
            let source = d.value.as_ref().unwrap();
            out.push(text("("));
            out.push(self.type_expr(source));
            out.push(text(")"));
            self.last_end = self.last_end.max(source.span.end);
        }
        // `record InvoiceId(str)`: no body.
        if d.head == DeclHead::Record && d.members.is_empty() {
            self.last_end = d.span.end;
            self.stmt_eol(d.span.end, &mut out);
            return Doc::Concat(out);
        }
        out.push(text(":"));
        let header_col = column(self.src, d.span.start);
        if let Some(first) = d.members.first() {
            self.eol_before(first.span().start, &mut out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, m) in d.members.iter().enumerate() {
            let start = m.span().start;
            // Methods and properties are set off by one blank line, as in
            // Black; between fields, blank lines are kept as written.
            let is_decl = |m: &Member| matches!(m, Member::Decl(_));
            let set_off = i > 0 && (is_decl(m) || is_decl(&d.members[i - 1]));
            let comment_first = self.peek().is_some_and(|c| c.start < start);
            if set_off && comment_first {
                let c = self.peek().unwrap().start;
                if blank_lines(self.src, self.last_end, c) == 0 {
                    items.push(Doc::HardLine);
                }
            }
            self.leading(start, &mut items, &mut first);
            let source_blank = blank_lines(self.src, self.last_end, start) > 0;
            if !first && (source_blank || (set_off && !comment_first)) {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = d.members.get(i + 1).map_or(limit, |n| n.span().start);
            items.push(match m {
                Member::Field(f) => self.field(f),
                Member::Decl(md) => self.decl(md, next),
                Member::Const(c) => self.constant(c),
            });
        }
        // Own-line comments after the last member, indented deeper than
        // the header, stay at the end of the record.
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
        Doc::Concat(out)
    }

    /// `[T, U: Eq]` after a declaration's name; nothing if it has none. A
    /// comment inside the brackets is kept by writing them as they are.
    fn type_params(&mut self, d: &Decl) -> Doc {
        let (Some(first), Some(last)) = (d.type_params.first(), d.type_params.last()) else {
            return Doc::Concat(Vec::new());
        };
        let span = first.span.to(last.span);
        let open = self.find(d.name.span.end, span.start, "[");
        let close = self.find(span.end, d.span.end, "]");
        let whole = Span {
            start: open,
            end: close + 1,
            ..span
        };
        if self.has_comment_in(whole) {
            return self.raw(whole);
        }
        let parts: Vec<String> = d
            .type_params
            .iter()
            .map(|p| match &p.bound {
                Some(b) => format!("{}: {}", p.name.name, self.type_text(b)),
                None => p.name.name.clone(),
            })
            .collect();
        text(format!("[{}]", parts.join(", ")))
    }

    fn has_comment_in(&self, span: Span) -> bool {
        self.comments[self.next..]
            .iter()
            .take_while(|c| c.start < span.end)
            .any(|c| c.start >= span.start)
    }

    /// `span` as written, taking the comments inside it.
    fn raw(&mut self, span: Span) -> Doc {
        while self.peek().is_some_and(|c| c.start < span.end) {
            self.take();
        }
        self.last_end = span.end;
        text(self.slice(span))
    }

    /// `enum Name[T] implements Eq:` and its cases, one per line.
    fn enum_decl(&mut self, d: &Decl, limit: usize) -> Doc {
        let mut out = vec![text("enum "), text(&d.name.name)];
        out.push(self.type_params(d));
        self.last_end = self.last_end.max(d.name.span.end);
        if let Some(rel) = &d.relation {
            out.push(text(" implements "));
            out.push(self.type_expr(&rel.target));
            self.last_end = rel.span.end;
        }
        out.push(text(":"));
        let header_col = column(self.src, d.span.start);
        if let Some(first) = d.variants.first() {
            self.eol_before(first.span.start, &mut out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for v in &d.variants {
            self.leading(v.span.start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, v.span.start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            items.push(self.variant(v));
        }
        self.trailing_block_comments(header_col, limit, &mut items);
        out.push(Doc::Indent(items));
        Doc::Concat(out)
    }

    /// `Name` or `Name(field: Type, ...)`.
    fn variant(&mut self, v: &Variant) -> Doc {
        let mut out = vec![text(&v.name.name)];
        if v.parens {
            if v.fields.is_empty() {
                out.push(text("()"));
            } else {
                let after = v.fields.last().unwrap().span.end;
                let close = self.find(after, v.span.end, ")");
                out.push(self.list(
                    "(",
                    ")",
                    &v.fields,
                    close,
                    close + 1,
                    true,
                    |f| f.span,
                    |f, field| {
                        Doc::Concat(vec![
                            text(&field.name.name),
                            text(": "),
                            f.type_expr(&field.ty),
                        ])
                    },
                ));
            }
        }
        self.last_end = v.span.end;
        self.stmt_eol(v.span.end, &mut out);
        Doc::Concat(out)
    }

    /// Own-line comments after the last item of a body, indented deeper than
    /// the header at `header_col`, stay at the end of the body.
    fn trailing_block_comments(&mut self, header_col: usize, limit: usize, items: &mut Vec<Doc>) {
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

    /// `name = value` in a `module` or `posting`.
    fn constant(&mut self, c: &Const) -> Doc {
        let mut out = vec![text(&c.name.name), text(" = ")];
        out.push(self.expr(&c.value, c.span.end));
        self.last_end = c.span.end;
        self.stmt_eol(c.span.end, &mut out);
        Doc::Concat(out)
    }

    /// `name: Type` or `name: Type = default`.
    fn field(&mut self, f: &Field) -> Doc {
        let end = f.span.end;
        let mut out = vec![text(if f.private.is_some() { "private " } else { "" })];
        out.extend([text(&f.name.name), text(": "), self.type_expr(&f.ty)]);
        if let Some(default) = &f.default {
            out.push(text(" = "));
            out.push(self.expr(default, end));
        }
        self.last_end = end;
        self.stmt_eol(end, &mut out);
        Doc::Concat(out)
    }

    fn type_expr(&mut self, t: &TypeExpr) -> Doc {
        text(self.type_text(t))
    }

    fn type_text(&self, t: &TypeExpr) -> String {
        match &t.kind {
            TypeExprKind::Name { name, args } if args.is_empty() => name.name.clone(),
            TypeExprKind::Name { name, args } => {
                let args: Vec<String> = args.iter().map(|a| self.type_text(a)).collect();
                format!("{}[{}]", name.name, args.join(", "))
            }
            TypeExprKind::None => "None".into(),
            TypeExprKind::Union(parts) => {
                let parts: Vec<String> = parts.iter().map(|a| self.type_text(a)).collect();
                parts.join(" | ")
            }
            TypeExprKind::Fn {
                params,
                ret,
                raises,
            } => {
                let params: Vec<String> = params.iter().map(|a| self.type_text(a)).collect();
                let mut out = format!("fn({}) -> {}", params.join(", "), self.type_text(ret));
                if let Some(r) = raises {
                    let types: Vec<String> = r.types.iter().map(|a| self.type_text(a)).collect();
                    out += &format!(" raises {}", types.join(" | "));
                }
                out
            }
            TypeExprKind::Paren(inner) => format!("({})", self.type_text(inner)),
            TypeExprKind::Error => self.slice(t.span).to_string(),
        }
    }

    /// A block after its header's `:`. `header_col` is the header's
    /// column; `limit` is where the next thing after the block starts.
    fn body(&mut self, block: &Block, header_col: usize, limit: usize, out: &mut Vec<Doc>) {
        if let Some(first) = block.stmts.first() {
            self.eol_before(first.span.start, out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, s) in block.stmts.iter().enumerate() {
            self.leading(s.span.start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, s.span.start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = block.stmts.get(i + 1).map_or(limit, |n| n.span.start);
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

    fn stmt(&mut self, s: &Stmt, limit: usize) -> Doc {
        let end = s.span.end;
        let mut out = Vec::new();
        match &s.kind {
            StmtKind::Let {
                target,
                ty,
                value,
                except,
            } => {
                out.push(text(match target {
                    BindTarget::Name(n) => n.name.as_str(),
                    BindTarget::Discard(_) => "_",
                }));
                if let Some(ty) = ty {
                    out.push(text(": "));
                    out.push(self.type_expr(ty));
                }
                out.push(text(" = "));
                if let Some(ex) = except {
                    out.push(self.expr(value, value.span.end));
                    self.last_end = value.span.end;
                    return self.except_clause(s, ex, out, limit);
                }
                out.push(self.expr(value, end));
            }
            StmtKind::Return(value) => {
                out.push(text("return"));
                if let Some(v) = value {
                    out.push(text(" "));
                    out.push(self.expr(v, end));
                }
            }
            StmtKind::Raise(value) => {
                out.push(text("raise"));
                if let Some(v) = value {
                    out.push(text(" "));
                    out.push(self.expr(v, end));
                }
            }
            StmtKind::Try { body, arms, .. } => return self.try_stmt(s, body, arms, limit),
            StmtKind::Pass => out.push(text("pass")),
            StmtKind::Expr(e) => out.push(self.expr(e, end)),
            StmtKind::If {
                branches,
                else_body,
            } => return self.if_stmt(s, branches, else_body.as_ref(), limit),
            StmtKind::Match { scrutinee, arms } => {
                return self.match_stmt(s, scrutinee, arms, limit)
            }
            StmtKind::Error => out.push(text(self.slice(s.span).trim_end())),
        }
        self.last_end = end;
        self.stmt_eol(end, &mut out);
        Doc::Concat(out)
    }

    /// ` except err:` and its block (or the one statement written after the
    /// colon on the same line).
    fn except_clause(&mut self, s: &Stmt, ex: &Except, mut out: Vec<Doc>, limit: usize) -> Doc {
        out.push(text(" except"));
        if let Some(b) = &ex.binding {
            out.push(text(" "));
            out.push(text(&b.name));
        }
        out.push(text(":"));
        let col = column(self.src, s.span.start);
        let one_line = match ex.block.stmts.as_slice() {
            [only] => {
                let colon = self.find(ex.span.start, only.span.start, ":");
                !self.src[colon..only.span.start].contains('\n')
                    && !self.has_comment_in(Span {
                        start: colon,
                        end: only.span.start,
                        ..s.span
                    })
            }
            _ => false,
        };
        if one_line {
            out.push(text(" "));
            out.push(self.stmt(&ex.block.stmts[0], limit));
        } else {
            self.body(&ex.block, col, limit, &mut out);
        }
        Doc::Concat(out)
    }

    /// `try:` and its `except` arms.
    fn try_stmt(&mut self, s: &Stmt, body: &Block, arms: &[ExceptArm], limit: usize) -> Doc {
        let col = column(self.src, s.span.start);
        let mut out = vec![text("try:")];
        self.last_end = s.span.start + "try".len();
        let first_arm = arms.first().map_or(limit, |a| a.span.start);
        self.body(body, col, first_arm, &mut out);
        for (i, arm) in arms.iter().enumerate() {
            self.clause_leading(arm.span.start, &mut out);
            out.push(Doc::HardLine);
            out.push(text("except"));
            let mut from = arm.span.start + "except".len();
            if let Some(p) = &arm.pattern {
                out.push(text(" "));
                out.push(self.pattern(p));
                from = p.span.end;
            }
            if let Some(g) = &arm.guard {
                out.push(text(" if "));
                out.push(self.expr(g, g.span.end));
                from = g.span.end;
            }
            out.push(text(":"));
            self.last_end = from;
            let next = arms.get(i + 1).map_or(limit, |n| n.span.start);
            let one_line = match arm.body.stmts.as_slice() {
                [only] => {
                    let colon = self.find(from, only.span.start, ":");
                    !self.src[colon..only.span.start].contains('\n')
                        && !self.has_comment_in(Span {
                            start: colon,
                            end: only.span.start,
                            ..s.span
                        })
                }
                _ => false,
            };
            if one_line {
                out.push(text(" "));
                out.push(self.stmt(&arm.body.stmts[0], next));
            } else {
                self.body(&arm.body, col, next, &mut out);
            }
        }
        Doc::Concat(out)
    }

    /// `match subject:` and its `case` arms.
    fn match_stmt(&mut self, s: &Stmt, scrutinee: &Expr, arms: &[MatchArm], limit: usize) -> Doc {
        let col = column(self.src, s.span.start);
        let mut out = vec![text("match "), self.expr(scrutinee, scrutinee.span.end)];
        out.push(text(":"));
        self.last_end = scrutinee.span.end;
        if let Some(first) = arms.first() {
            self.eol_before(first.span.start, &mut out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, arm) in arms.iter().enumerate() {
            self.leading(arm.span.start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, arm.span.start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = arms.get(i + 1).map_or(limit, |n| n.span.start);
            items.push(self.arm(arm, next));
        }
        self.trailing_block_comments(col, limit, &mut items);
        out.push(Doc::Indent(items));
        Doc::Concat(out)
    }

    /// `case pattern if guard:` and its body.
    fn arm(&mut self, arm: &MatchArm, limit: usize) -> Doc {
        let mut out = vec![text("case "), self.pattern(&arm.pattern)];
        self.last_end = arm.pattern.span.end;
        if let Some(g) = &arm.guard {
            out.push(text(" if "));
            out.push(self.expr(g, g.span.end));
            self.last_end = g.span.end;
        }
        out.push(text(":"));
        self.body(&arm.body, column(self.src, arm.span.start), limit, &mut out);
        Doc::Concat(out)
    }

    /// A pattern on one line; written as it is when a comment is inside it.
    fn pattern(&mut self, p: &Pattern) -> Doc {
        if self.has_comment_in(p.span) {
            return self.raw(p.span);
        }
        text(self.pattern_text(p))
    }

    fn pattern_text(&self, p: &Pattern) -> String {
        let join = |ps: &[Pattern]| {
            ps.iter()
                .map(|x| self.pattern_text(x))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match &p.kind {
            PatternKind::Wildcard => "_".into(),
            PatternKind::Binding(n) => n.name.clone(),
            PatternKind::Literal(lit) => {
                let src = self.slice(p.span);
                match lit {
                    Literal::Int(_) | Literal::Float(_) => number(src),
                    Literal::Str(_) => string(src),
                    Literal::Bool(b) => if *b { "True" } else { "False" }.into(),
                }
            }
            PatternKind::None => "None".into(),
            PatternKind::Ctor { name, targs, args } => {
                let head = match targs {
                    None => name.name.clone(),
                    Some(ts) => {
                        let ts: Vec<String> = ts.iter().map(|t| self.type_text(t)).collect();
                        format!("{}[{}]", name.name, ts.join(", "))
                    }
                };
                match args {
                    None => head,
                    Some(args) => {
                        let args: Vec<String> = args
                            .iter()
                            .map(|a| match &a.name {
                                Some(n) => format!("{}={}", n.name, self.pattern_text(&a.pat)),
                                None => self.pattern_text(&a.pat),
                            })
                            .collect();
                        format!("{head}({})", args.join(", "))
                    }
                }
            }
            PatternKind::Or(alts) => alts
                .iter()
                .map(|x| self.pattern_text(x))
                .collect::<Vec<_>>()
                .join(" | "),
            PatternKind::As { pat, name } => format!("{} as {}", self.pattern_text(pat), name.name),
            PatternKind::Paren(inner) => format!("({})", self.pattern_text(inner)),
            PatternKind::Tuple(items) if items.len() == 1 => {
                format!("({},)", self.pattern_text(&items[0]))
            }
            PatternKind::Tuple(items) => format!("({})", join(items)),
            PatternKind::List { items, rest } => {
                let mut parts: Vec<String> = items.iter().map(|x| self.pattern_text(x)).collect();
                if let Some(r) = rest {
                    parts.push(format!(
                        "*{}",
                        r.name.as_ref().map_or("_", |n| n.name.as_str())
                    ));
                }
                format!("[{}]", parts.join(", "))
            }
            PatternKind::Error => self.slice(p.span).to_string(),
        }
    }

    fn if_stmt(
        &mut self,
        s: &Stmt,
        branches: &[CondBlock],
        else_body: Option<&Block>,
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span.start);
        let last_body_end = branches.last().map_or(s.span.start, |b| b.body.span.end);
        let else_kw = else_body.map(|b| self.find(last_body_end, b.span.start, "else"));
        let mut out = Vec::new();
        for (i, b) in branches.iter().enumerate() {
            if i > 0 {
                self.clause_leading(b.span.start, &mut out);
                out.push(Doc::HardLine);
            }
            out.push(text(if i == 0 { "if " } else { "elif " }));
            out.push(self.expr(&b.cond, b.cond.span.end));
            out.push(text(":"));
            self.last_end = b.cond.span.end;
            let next = branches
                .get(i + 1)
                .map(|n| n.span.start)
                .or(else_kw)
                .unwrap_or(limit);
            self.body(&b.body, col, next, &mut out);
        }
        if let (Some(body), Some(kw)) = (else_body, else_kw) {
            self.clause_leading(kw, &mut out);
            out.push(Doc::HardLine);
            out.push(text("else:"));
            self.last_end = kw + "else".len();
            self.body(body, col, limit, &mut out);
        }
        Doc::Concat(out)
    }

    /// Comments before an `elif` or `else`, at the `if`'s indentation.
    fn clause_leading(&mut self, pos: usize, out: &mut Vec<Doc>) {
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
    fn expr(&mut self, e: &Expr, parent_end: usize) -> Doc {
        let mut out = Vec::new();
        if self.depth > 0 {
            self.all_before(e.span.start, &mut out);
        }
        out.push(self.expr_kind(e));
        self.trailing_eol(e.span.end, parent_end, &mut out);
        if out.len() == 1 {
            out.pop().unwrap()
        } else {
            Doc::Concat(out)
        }
    }

    fn expr_kind(&mut self, e: &Expr) -> Doc {
        let end = e.span.end;
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) => text(number(self.slice(e.span))),
            ExprKind::Str(_) => text(string(self.slice(e.span))),
            ExprKind::FStr(_) => text(self.slice(e.span)),
            ExprKind::Bool(true) => text("True"),
            ExprKind::Bool(false) => text("False"),
            ExprKind::None => text("None"),
            ExprKind::Name(n) => text(n),
            ExprKind::Call { func, args } => {
                let func = self.expr(func, end);
                let args = self.list(
                    "(",
                    ")",
                    args,
                    end - 1,
                    end,
                    true,
                    |a| a.span,
                    |f, a| f.arg(a),
                );
                Doc::Concat(vec![func, args])
            }
            ExprKind::Field { base, name } => {
                Doc::Concat(vec![self.expr(base, end), text("."), text(&name.name)])
            }
            ExprKind::Index { base, index } => {
                let base = self.expr(base, end);
                let index = self.list(
                    "[",
                    "]",
                    std::slice::from_ref(&**index),
                    end - 1,
                    end,
                    false,
                    |i| i.span,
                    |f, i| f.expr(i, i.span.end),
                );
                Doc::Concat(vec![base, index])
            }
            ExprKind::Paren(inner) => self.list(
                "(",
                ")",
                std::slice::from_ref(&**inner),
                end - 1,
                end,
                false,
                |i| i.span,
                |f, i| f.expr(i, i.span.end),
            ),
            ExprKind::Unary { op, operand, .. } => {
                let op = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "not ",
                };
                Doc::Concat(vec![text(op), self.expr(operand, end)])
            }
            ExprKind::Binary { .. } => self.binary(e),
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                let if_kw = self.find(then.span.end, cond.span.start, "if");
                let else_kw = self.find(cond.span.end, otherwise.span.start, "else");
                let mut out = vec![self.expr(then, end)];
                self.break_before(if_kw, &mut out);
                out.push(text("if "));
                out.push(self.expr(cond, end));
                self.break_before(else_kw, &mut out);
                out.push(text("else "));
                out.push(self.expr(otherwise, end));
                group(out)
            }
            ExprKind::List(items) => self.list(
                "[",
                "]",
                items,
                end - 1,
                end,
                true,
                |i| i.span,
                |f, i| f.expr(i, i.span.end),
            ),
            ExprKind::Tuple(items) => self.list(
                "(",
                ")",
                items,
                end - 1,
                end,
                true,
                |i| i.span,
                |f, i| f.expr(i, i.span.end),
            ),
            ExprKind::Comprehension { elem, clauses } => self.comprehension(elem, clauses, end),
            ExprKind::Lambda(l) => {
                let params: Vec<String> = l
                    .params
                    .iter()
                    .map(|p| match &p.ty {
                        Some(t) => format!("{}: {}", p.name.name, self.type_text(t)),
                        None => p.name.name.clone(),
                    })
                    .collect();
                let mut head = format!("fn({})", params.join(", "));
                if let Some(r) = &l.ret {
                    head += &format!(" -> {}", self.type_text(r));
                }
                head += " => ";
                Doc::Concat(vec![text(head), self.expr(&l.body, end)])
            }
            ExprKind::Error => text(self.slice(e.span)),
        }
    }

    /// `[elem for x in xs if p]`: flat if it fits, otherwise the element
    /// and each clause on its own line.
    fn comprehension(&mut self, elem: &Expr, clauses: &[CompClause], end: usize) -> Doc {
        self.depth += 1;
        let mut inner = vec![Doc::SoftLine];
        self.all_before(elem.span.start, &mut inner);
        inner.push(self.expr(elem, end));
        for c in clauses {
            let span = c.span();
            self.eol_before(span.start, &mut inner);
            inner.push(Doc::Line);
            self.all_before(span.start, &mut inner);
            match c {
                CompClause::For { target, iter, .. } => {
                    let name = match target {
                        CompTarget::Name(n) => n.name.as_str(),
                        CompTarget::Discard(_) => "_",
                    };
                    inner.push(text(format!("for {name} in ")));
                    inner.push(self.expr(iter, end));
                }
                CompClause::If { cond, .. } => {
                    inner.push(text("if "));
                    inner.push(self.expr(cond, end));
                }
            }
            self.trailing_eol(span.end, end, &mut inner);
        }
        self.eol_before(end - 1, &mut inner);
        self.all_before(end - 1, &mut inner);
        self.depth -= 1;
        group(vec![
            text("["),
            Doc::Indent(inner),
            Doc::SoftLine,
            text("]"),
        ])
    }

    /// A place where a broken group starts a new line, just before the
    /// token at `pos`; outside brackets, a plain space.
    fn break_before(&mut self, pos: usize, out: &mut Vec<Doc>) {
        if self.depth == 0 {
            out.push(text(" "));
            return;
        }
        self.eol_before(pos, out);
        out.push(Doc::Line);
        self.all_before(pos, out);
    }

    fn binary(&mut self, e: &Expr) -> Doc {
        let end = e.span.end;
        let mut first = e;
        let mut rest = Vec::new();
        // Flatten a left-associative chain of one precedence level:
        // `a + b - c` prints as one group that breaks before each operator.
        while let ExprKind::Binary {
            op,
            op_span,
            lhs,
            rhs,
        } = &first.kind
        {
            rest.push((*op, *op_span, &**rhs));
            let chains = |o: BinOp| level(o).is_some() && level(o) == level(*op);
            match &lhs.kind {
                ExprKind::Binary { op: inner, .. } if chains(*inner) => first = lhs,
                _ => {
                    first = lhs;
                    break;
                }
            }
        }
        rest.reverse();
        let mut out = vec![self.expr(first, end)];
        for (op, op_span, rhs) in rest {
            self.break_before(op_span.start, &mut out);
            out.push(text(op.as_str()));
            let eol_pending = self.depth > 0
                && self
                    .peek()
                    .is_some_and(|c| !c.own_line && c.start < rhs.span.start);
            if eol_pending {
                self.eol_before(rhs.span.start, &mut out);
                out.push(Doc::HardLine);
            } else {
                out.push(text(" "));
            }
            out.push(self.expr(rhs, end));
        }
        group(out)
    }

    fn arg(&mut self, a: &Arg) -> Doc {
        match &a.name {
            Some(name) => Doc::Concat(vec![
                text(&name.name),
                text("="),
                self.expr(&a.value, a.span.end),
            ]),
            None => self.expr(&a.value, a.span.end),
        }
    }

    /// A bracketed list: `open`, the items, `close` (at offset
    /// `close_pos`; the owning node ends at `end`). Flat if it fits,
    /// otherwise one item per line, with a trailing comma if `commas`.
    #[allow(clippy::too_many_arguments)]
    fn list<T>(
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

/// Precedence levels whose chains are flattened (left-associative ones).
fn level(op: BinOp) -> Option<u8> {
    Some(match op {
        BinOp::Or => 0,
        BinOp::And => 1,
        BinOp::Add | BinOp::Sub => 2,
        BinOp::Mul | BinOp::Div | BinOp::FloorDiv | BinOp::Mod => 3,
        _ => return None,
    })
}

/// A number literal as written, with Ruff's normalizations: lowercase
/// prefix and exponent, uppercase hex digits.
fn number(lit: &str) -> String {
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

/// A (non-f) string literal with normalized quotes: `"` unless the
/// content has more double quotes than single ones. Escapes other than
/// those of quote characters are kept as written.
fn string(lit: &str) -> String {
    enum Unit<'s> {
        Quote(char),
        Raw(&'s str),
    }
    let body = &lit[1..lit.len() - 1];
    let mut units = Vec::new();
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some((_, q @ ('\'' | '"'))) => units.push(Unit::Quote(q)),
                Some((j, n)) => units.push(Unit::Raw(&body[i..j + n.len_utf8()])),
                None => units.push(Unit::Raw(&body[i..])),
            },
            '\'' | '"' => units.push(Unit::Quote(c)),
            _ => units.push(Unit::Raw(&body[i..i + c.len_utf8()])),
        }
    }
    let count = |q: char| {
        units
            .iter()
            .filter(|u| matches!(u, Unit::Quote(c) if *c == q))
            .count()
    };
    let quote = if count('"') > count('\'') { '\'' } else { '"' };
    let mut out = String::with_capacity(lit.len());
    out.push(quote);
    for u in &units {
        match u {
            Unit::Quote(c) if *c == quote => {
                out.push('\\');
                out.push(*c);
            }
            Unit::Quote(c) => out.push(*c),
            Unit::Raw(s) => out.push_str(s),
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format_source(src).unwrap_or_else(|d| panic!("{d:?}"))
    }

    #[test]
    fn quotes() {
        assert_eq!(string("'abc'"), "\"abc\"");
        assert_eq!(string("'a\"b'"), "'a\"b'");
        assert_eq!(string("\"a'b\""), "\"a'b\"");
        assert_eq!(string("'it\\'s'"), "\"it's\"");
        assert_eq!(string("'\\\\'"), "\"\\\\\"");
        assert_eq!(string("'say \\\"hi\\\"'"), "'say \"hi\"'");
        assert_eq!(string("'\\x41 \\n é'"), "\"\\x41 \\n é\"");
    }

    #[test]
    fn numbers() {
        assert_eq!(number("0XfF"), "0xFF");
        assert_eq!(number("0O17"), "0o17");
        assert_eq!(number("1E5"), "1e5");
        assert_eq!(number("1_000"), "1_000");
        assert_eq!(number("- 9223372036854775808"), "-9223372036854775808");
    }

    #[test]
    fn simple_function() {
        let src = "def  f( a:int,b : str )->int :\n  x=a+1\n  return x\n";
        assert_eq!(
            fmt(src),
            "def f(a: int, b: str) -> int:\n    x = a + 1\n    return x\n"
        );
    }

    #[test]
    fn format_specs_are_kept_verbatim() {
        let src = "def f(n: int) -> str:\n    return f\"{n:>8,}|{ n :02}|{'Year':<4}|{n}\"\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn refuses_syntax_errors() {
        assert!(format_source("def f(:\n").is_err());
    }

    #[test]
    fn empty_file() {
        assert_eq!(fmt(""), "");
        assert_eq!(fmt("\n\n"), "");
        assert_eq!(fmt("# only\n\n\n\n# comments"), "# only\n\n\n# comments\n");
    }
}
