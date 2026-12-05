//! A hand-written, resilient recursive-descent parser with precedence
//! climbing for expressions.
//!
//! The parser never stops at the first error. Recovery points:
//! - a statement that fails records one error and skips to the next line at
//!   the same or a lower indentation (its nested block, if any, is skipped
//!   with it) and becomes [`StmtKind::Error`];
//! - a broken declaration header skips to the next top-level declaration.
//!
//! Internally, parse functions return `Err(Recover)` after reporting a
//! diagnostic; the nearest recovery point catches it. Tokens of kind
//! [`TokenKind::Error`] were already reported by the lexer, so every
//! "expected ..." error that would land on one is suppressed. Together these
//! keep one mistake to one diagnostic.

use crate::diag::Diagnostic;
use crate::span::{FileId, Span};
use crate::syntax::ast::*;
use crate::syntax::lexer::{self, Comment, FStrPiece, Token, TokenKind as T};

pub struct ParseOutput {
    pub module: Module,
    pub comments: Vec<Comment>,
    /// Lexer and parser diagnostics, sorted by position.
    pub diagnostics: Vec<Diagnostic>,
}

/// Lex and parse one file.
pub fn parse(file: FileId, src: &str) -> ParseOutput {
    crate::stack::with_large_stack(|| parse_here(file, src))
}

fn parse_here(file: FileId, src: &str) -> ParseOutput {
    let lexed = lexer::lex(file, src);
    let mut p = Parser::new(file, src, lexed.tokens);
    p.unclosed = lexed.unclosed;
    let module = p.module();
    let mut diagnostics = lexed.diagnostics;
    diagnostics.extend(p.diags);
    if !p.too_deep {
        diagnostics.extend(check_nesting(src, &module));
    }
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    ParseOutput {
        module,
        comments: lexed.comments,
        diagnostics,
    }
}

/// How deeply expressions and blocks may nest, counted together: the same
/// limit as Python's on nested parentheses. Later stages recurse over the
/// tree, and so does the build of the generated program, so the limit keeps
/// every stage well inside its stack.
pub const MAX_NESTING: usize = 200;

fn too_deep_diagnostic(span: Span) -> Diagnostic {
    Diagnostic::error(span, "this is nested too deeply")
        .with_note(format!(
            "expressions and blocks can be nested at most {MAX_NESTING} levels deep"
        ))
        .with_note("give part of it a name, or move part of it into a function")
}

/// The first line of `span`'s text.
fn first_line(src: &str, span: Span) -> Span {
    let text = &src[span.start..span.end];
    let len = text.find('\n').unwrap_or(text.len());
    Span::new(
        span.file,
        span.start,
        span.start + text[..len].trim_end().len(),
    )
}

/// One "nested too deeply" error for each function whose tree is deeper
/// than [`MAX_NESTING`] (as a long chain like `1 + 1 + ... + 1` is, though
/// parsing it doesn't recurse), at the innermost statement holding the
/// deepest point. Walks the tree without recursion.
fn check_nesting(src: &str, module: &Module) -> Vec<Diagnostic> {
    enum Node<'a> {
        Stmt(&'a Stmt),
        Expr(&'a Expr),
    }
    let mut diags = Vec::new();
    let members = module.decls.iter().flat_map(|d| {
        d.members.iter().filter_map(|m| match m {
            Member::Decl(d) => Some(d),
            Member::Field(_) | Member::Const(_) => None,
        })
    });
    for decl in module.decls.iter().chain(members) {
        let Some(body) = &decl.body else { continue };
        // (node, its depth, the innermost statement around it)
        let mut stack: Vec<(Node, usize, Span)> = body
            .stmts
            .iter()
            .map(|s| (Node::Stmt(s), 1, s.span))
            .collect();
        while let Some((node, depth, stmt)) = stack.pop() {
            if depth > MAX_NESTING {
                diags.push(too_deep_diagnostic(first_line(src, stmt)));
                break;
            }
            let d = depth + 1;
            match node {
                Node::Stmt(s) => match &s.kind {
                    StmtKind::Let { value: e, .. }
                    | StmtKind::Return(Some(e))
                    | StmtKind::Raise(Some(e))
                    | StmtKind::Expr(e) => stack.push((Node::Expr(e), d, s.span)),
                    StmtKind::Try { body, arms, .. } => {
                        stack.extend(body.stmts.iter().map(|s| (Node::Stmt(s), d, s.span)));
                        for arm in arms {
                            if let Some(g) = &arm.guard {
                                stack.push((Node::Expr(g), d, s.span));
                            }
                            stack.extend(arm.body.stmts.iter().map(|s| (Node::Stmt(s), d, s.span)));
                        }
                    }
                    StmtKind::If {
                        branches,
                        else_body,
                    } => {
                        let blocks = branches.iter().map(|b| &b.body).chain(else_body);
                        for b in branches {
                            stack.push((Node::Expr(&b.cond), d, s.span));
                        }
                        for b in blocks {
                            stack.extend(b.stmts.iter().map(|s| (Node::Stmt(s), d, s.span)));
                        }
                    }
                    StmtKind::Match { scrutinee, arms } => {
                        stack.push((Node::Expr(scrutinee), d, s.span));
                        for arm in arms {
                            if let Some(g) = &arm.guard {
                                stack.push((Node::Expr(g), d, s.span));
                            }
                            stack.extend(arm.body.stmts.iter().map(|s| (Node::Stmt(s), d, s.span)));
                        }
                    }
                    StmtKind::Return(None)
                    | StmtKind::Raise(None)
                    | StmtKind::Pass
                    | StmtKind::Error => {}
                },
                Node::Expr(e) => {
                    let kids: Vec<&Expr> = match &e.kind {
                        ExprKind::Paren(x)
                        | ExprKind::Unary { operand: x, .. }
                        | ExprKind::Field { base: x, .. } => vec![x],
                        ExprKind::Binary { lhs, rhs, .. }
                        | ExprKind::Index {
                            base: lhs,
                            index: rhs,
                        } => vec![lhs, rhs],
                        ExprKind::Cond {
                            then,
                            cond,
                            otherwise,
                        } => vec![then, cond, otherwise],
                        ExprKind::Call { func, args } => std::iter::once(&**func)
                            .chain(args.iter().map(|a| &a.value))
                            .collect(),
                        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().collect(),
                        ExprKind::Lambda(l) => vec![&l.body],
                        ExprKind::Comprehension { elem, clauses } => std::iter::once(&**elem)
                            .chain(clauses.iter().map(|c| match c {
                                CompClause::For { iter, .. } => iter,
                                CompClause::If { cond, .. } => cond,
                            }))
                            .collect(),
                        ExprKind::FStr(parts) => parts
                            .iter()
                            .filter_map(|p| match p {
                                FStrPart::Expr(x, _) => Some(x),
                                FStrPart::Lit { .. } => None,
                            })
                            .collect(),
                        ExprKind::Int(_)
                        | ExprKind::Float(_)
                        | ExprKind::Str(_)
                        | ExprKind::Bool(_)
                        | ExprKind::None
                        | ExprKind::Name(_)
                        | ExprKind::Error => Vec::new(),
                    };
                    stack.extend(kids.into_iter().map(|x| (Node::Expr(x), d, stmt)));
                }
            }
        }
    }
    diags
}

/// Marker: a diagnostic has been reported; unwind to a recovery point.
struct Recover;

type PResult<T> = Result<T, Recover>;

/// What kind of body a hook (`def` without `self`) is being parsed in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HookCtx {
    /// Not in a hook-bearing body: ordinary record methods and functions.
    None,
    /// `contract`: a hook may have no body.
    Contract,
    /// `module ... implements`: ordinary annotated hooks.
    Impl,
    /// `posting`: parameter and return annotations may be left out.
    Posting,
}

/// Top-level head words other than `def`. They are not reserved: they start
/// a declaration only at the start of a top-level line, followed by a name.
const TYPE_HEADS: &[&str] = &["record", "type", "enum", "contract", "module", "posting"];

struct Parser<'a> {
    file: FileId,
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    /// End of the last consumed token that is not a layout token.
    prev_end: usize,
    diags: Vec<Diagnostic>,
    /// The last `colon_or_missing` found no `:` and went on anyway.
    colon_was_missing: bool,
    /// See `LexOutput::unclosed`.
    unclosed: Vec<(usize, usize)>,
    /// Parsing an f-string's embedded expression.
    embedded: bool,
    /// How many nested constructs are being parsed right now (see
    /// [`MAX_NESTING`]).
    depth: usize,
    /// "nested too deeply" has been reported.
    too_deep: bool,
    /// The kind of hook body being parsed.
    hooks: HookCtx,
}

fn reserved_message(word: &str) -> String {
    const LOOP: &str = "use recursion (a self call in `return` position compiles to a loop)";
    match word {
        "while" => format!("`while` loops don't exist in Ouro; {LOOP}"),
        "for" => format!(
            "`for` loops don't exist in Ouro; {LOOP}, or a list comprehension `[f(x) for x in xs]` to build a list"
        ),
        "break" | "continue" => {
            format!("`{word}` doesn't exist in Ouro because there are no loops; {LOOP}")
        }
        "class" => {
            "`class` doesn't exist in Ouro; data types are declared with `record` and `enum`".into()
        }
        "lambda" => "`lambda` doesn't exist in Ouro; write `fn(x) => x * 2`".into(),
        "global" | "nonlocal" => {
            format!("`{word}` doesn't exist in Ouro; bindings are immutable, so pass values as arguments and return new ones")
        }
        "finally" => "`finally` doesn't exist in Ouro; errors return early instead of unwinding, so there is nothing to clean up on the way out".into(),
        "del" => "`del` doesn't exist in Ouro; bindings are immutable".into(),
        "yield" => "`yield` doesn't exist in Ouro; return a list instead".into(),
        "with" => "`with` doesn't exist in Ouro".into(),
        "assert" => "`assert` doesn't exist in Ouro".into(),
        "async" | "await" => format!("`{word}` isn't supported yet"),
        "import" | "from" => format!("`{word}` must start a line: `import x` or `from x import a`"),
        _ => format!("`{word}` is a reserved word and can't be used here"),
    }
}

impl<'a> Parser<'a> {
    fn new(file: FileId, src: &'a str, tokens: Vec<Token>) -> Parser<'a> {
        let prev_end = tokens.first().map(|t| t.span.start).unwrap_or(0);
        Parser {
            file,
            src,
            tokens,
            pos: 0,
            prev_end,
            diags: Vec::new(),
            colon_was_missing: false,
            unclosed: Vec::new(),
            embedded: false,
            depth: 0,
            too_deep: false,
            hooks: HookCtx::None,
        }
    }

    /// Go one nesting level deeper, or report that the code is nested too
    /// deeply (at the current token).
    fn deeper(&mut self) -> PResult<()> {
        if self.depth >= MAX_NESTING {
            if !self.too_deep {
                self.too_deep = true;
                let span = self.span();
                self.diags.push(too_deep_diagnostic(span));
            }
            return Err(Recover);
        }
        self.depth += 1;
        Ok(())
    }

    /// Run `f` one nesting level deeper (see [`Parser::deeper`]).
    fn nested<R>(&mut self, f: impl FnOnce(&mut Self) -> PResult<R>) -> PResult<R> {
        self.deeper()?;
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// Run `f`, which parses a chain like `a + b + c` and calls
    /// [`Parser::deeper`] for each link, and restore the depth after. Each
    /// link nests the tree one level deeper on the left, so counting links
    /// keeps a long chain from building a tree too deep for later stages
    /// (or for dropping it).
    fn chain(&mut self, f: impl FnOnce(&mut Self) -> PResult<Expr>) -> PResult<Expr> {
        let depth = self.depth;
        let r = f(self);
        self.depth = depth;
        r
    }

    // ----- token access -------------------------------------------------

    fn tok(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self) -> &T {
        &self.tok().kind
    }

    fn peek_nth(&self, n: usize) -> &T {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind
    }

    fn span(&self) -> Span {
        self.tok().span
    }

    fn at(&self, kind: &T) -> bool {
        self.peek() == kind
    }

    fn at_eof(&self) -> bool {
        self.at(&T::Eof)
    }

    fn bump(&mut self) -> Token {
        let tok = self.tok().clone();
        if !matches!(tok.kind, T::Newline | T::Indent | T::Dedent | T::Eof) {
            self.prev_end = tok.span.end;
        }
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &T) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn sp(&self, start: usize, end: usize) -> Span {
        Span::new(self.file, start, end.max(start))
    }

    /// Span from `start` to the end of the last consumed token.
    fn since(&self, start: usize) -> Span {
        self.sp(start, self.prev_end)
    }

    fn at_line_end(&self) -> bool {
        matches!(self.peek(), T::Newline | T::Dedent | T::Eof)
    }

    // ----- diagnostics --------------------------------------------------

    /// Where an error about the current token should point: at the token,
    /// or just after the previous token if the current one is a line end.
    fn error_span(&self) -> Span {
        match self.peek() {
            T::Newline | T::Dedent | T::Eof | T::Indent => Span::point(self.file, self.prev_end),
            _ => self.span(),
        }
    }

    fn describe(&self) -> String {
        match self.peek() {
            T::Newline | T::Dedent => "the end of the line".into(),
            T::Eof if self.embedded => "`}`".into(),
            T::Eof => "the end of the file".into(),
            T::Indent => "an indented line".into(),
            T::Str(_) | T::FStr(_) => "a string".into(),
            _ => format!("`{}`", &self.src[self.span().start..self.span().end]),
        }
    }

    /// Report `message` at the current token unless the lexer already
    /// reported it.
    fn error_here(&mut self, message: impl Into<String>) -> Recover {
        let span = self.error_span();
        if !self.line_has_lexer_error() && !self.in_unclosed(span.start) {
            self.diags.push(Diagnostic::error(span, message));
        }
        Recover
    }

    /// A comprehension's `for` with a tuple pattern.
    fn tuple_target_error(&mut self) {
        let _ = self.error_here("a comprehension's `for` binds one name");
        if let Some(d) = self.diags.pop() {
            self.diags.push(
                d.with_note(
                    "to take a tuple apart, write a helper that does `match t:` with `case (a, b):`",
                )
                .with_note("then call it from the comprehension: `[area(t) for t in pairs]`"),
            );
        }
    }

    /// An `except` that is neither after a binding nor in a `try`.
    fn stray_except(&mut self) -> Recover {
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

    fn expected(&mut self, what: &str) -> Recover {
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
    fn in_unclosed(&self, at: usize) -> bool {
        self.unclosed
            .iter()
            .any(|&(from, to)| from < at && at <= to)
    }

    fn error_at(&mut self, span: Span, message: impl Into<String>) {
        if !self.line_has_lexer_error() && !self.in_unclosed(span.start) {
            self.diags.push(Diagnostic::error(span, message));
        }
    }

    /// Whether the logical line around the current token contains a token
    /// the lexer already reported. The parser then stays quiet about that
    /// line: its trouble is almost always a consequence of the same mistake
    /// (an unmatched bracket, an unterminated string, ...).
    fn line_has_lexer_error(&self) -> bool {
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

    fn expect(&mut self, kind: &T, what: &str) -> PResult<Token> {
        if self.at(kind) {
            Ok(self.bump())
        } else {
            Err(self.expected(what))
        }
    }

    // ----- recovery -----------------------------------------------------

    /// Skip to just past the end of the current line.
    fn skip_line(&mut self) {
        while !matches!(self.peek(), T::Newline | T::Eof) {
            self.bump();
        }
        self.eat(&T::Newline);
    }

    /// Skip the rest of this statement: the rest of its line and any block
    /// indented under it.
    fn skip_stmt(&mut self) {
        self.skip_line();
        if self.at(&T::Indent) {
            let mut depth = 0usize;
            loop {
                match self.peek() {
                    T::Indent => depth += 1,
                    T::Dedent => {
                        depth -= 1;
                        if depth == 0 {
                            self.bump();
                            break;
                        }
                    }
                    T::Eof => break,
                    _ => {}
                }
                self.bump();
            }
        }
    }

    /// If a `:` appears later on this line, skip to it and return true.
    fn skip_to_colon_on_line(&mut self) -> bool {
        let mut i = self.pos;
        while i < self.tokens.len() {
            match self.tokens[i].kind {
                T::Colon => {
                    while self.pos < i {
                        self.bump();
                    }
                    return true;
                }
                T::Newline | T::Eof => return false,
                _ => i += 1,
            }
        }
        false
    }

    /// Whether the current token starts a top-level type declaration
    /// (`record`, `type`, ...: its head word followed by a name).
    fn at_type_head(&self) -> bool {
        // `newtype` is no longer a head, but recovery stops there so that
        // each use of it gets its own error.
        matches!(self.peek(), T::Name(w) if TYPE_HEADS.contains(&w.as_str()) || w == "newtype")
            && matches!(self.peek_nth(1), T::Name(_))
    }

    /// `newtype Name = Base` from before distinct types were records:
    /// report it with the record spelling and skip it.
    fn old_newtype(&mut self) {
        let span = self.span();
        let name = match self.peek_nth(1) {
            T::Name(n) => n.clone(),
            _ => "Name".into(),
        };
        let base = match (self.peek_nth(2), self.peek_nth(3)) {
            (T::Assign, T::Name(b)) => b.clone(),
            _ => "Base".into(),
        };
        self.diags.push(
            Diagnostic::error(span, "`newtype` isn't a declaration in Ouro").with_note(format!(
                "a distinct type is a record that wraps one value: `record {name}({base})`"
            )),
        );
        self.bump();
        self.skip_to_top_level();
    }

    /// Skip to the next declaration at the start of a top-level line, or the
    /// end of the file.
    fn skip_to_top_level(&mut self) {
        let mut depth = 0usize;
        let mut line_start = false;
        loop {
            match self.peek() {
                T::Eof => return,
                T::Def if depth == 0 && line_start => return,
                T::Reserved(w) if depth == 0 && line_start && (*w == "import" || *w == "from") => {
                    return
                }
                T::Name(w)
                    if depth == 0
                        && line_start
                        && (w == "private" || matches!(self.peek_nth(1), T::Assign | T::Colon)) =>
                {
                    return
                }
                _ if depth == 0 && line_start && self.at_type_head() => return,
                T::Indent => depth += 1,
                T::Dedent => depth = depth.saturating_sub(1),
                _ => {}
            }
            line_start = matches!(self.peek(), T::Newline | T::Dedent)
                || (line_start && self.at(&T::Indent));
            self.bump();
        }
    }

    // ----- declarations -------------------------------------------------

    fn module(&mut self) -> Module {
        let mut decls = Vec::new();
        let mut imports = Vec::new();
        loop {
            match self.peek().clone() {
                T::Eof => break,
                T::Reserved(w) if w == "import" || w == "from" => {
                    if let Some(i) = self.import() {
                        imports.push(i);
                    }
                }
                T::Name(w)
                    if w == "private"
                        && matches!(self.peek_nth(1), T::Def | T::Name(_))
                        && !matches!(self.peek_nth(2), T::Eof) =>
                {
                    let kw = self.bump().span;
                    if let Some(mut d) = self.top_decl() {
                        d.private = Some(kw);
                        d.span = kw.to(d.span);
                        decls.push(d);
                    }
                }
                T::Name(_) if matches!(self.peek_nth(1), T::Assign | T::Colon) => {
                    if let Some(d) = self.value_decl() {
                        decls.push(d);
                    }
                }
                T::Newline | T::Dedent => {
                    self.bump();
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, false) {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "record" && matches!(self.peek_nth(1), T::Name(_)) => {
                    if let Some(d) = self.record() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "enum" && matches!(self.peek_nth(1), T::Name(_)) => {
                    if let Some(d) = self.enum_decl() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "type" && matches!(self.peek_nth(1), T::Name(_)) => {
                    if let Some(d) = self.type_decl() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "newtype" && matches!(self.peek_nth(1), T::Name(_)) => {
                    self.old_newtype();
                }
                T::Name(w) if w == "property" && matches!(self.peek_nth(1), T::Name(_)) => {
                    let span = self.span();
                    self.error_at(span, "a `property` belongs inside a `record`");
                    self.skip_to_top_level();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.skip_to_top_level();
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_to_top_level();
                }
                T::For => {
                    let span = self.span();
                    self.error_at(span, reserved_message("for"));
                    self.skip_to_top_level();
                }
                T::Name(w)
                    if matches!(w.as_str(), "contract" | "module" | "posting")
                        && matches!(self.peek_nth(1), T::Name(_)) =>
                {
                    if let Some(d) = self.hook_decl() {
                        decls.push(d);
                    }
                }
                _ => {
                    if !self.line_has_lexer_error() {
                        let span = self.span();
                        self.diags.push(
                            Diagnostic::error(span, "expected a declaration (`def`, `record`, `enum` or `type`) at the top level")
                                .with_note("statements belong inside a function, such as `def main() -> None:`"),
                        );
                    }
                    self.skip_to_top_level();
                }
            }
        }
        Module {
            imports,
            decls,
            span: self.sp(0, self.src.len()),
        }
    }

    /// A declaration after `private`.
    fn top_decl(&mut self) -> Option<Decl> {
        match self.peek().clone() {
            T::Def => self.def(DeclHead::Def, false),
            T::Name(w) if w == "record" && matches!(self.peek_nth(1), T::Name(_)) => self.record(),
            T::Name(w) if w == "type" && matches!(self.peek_nth(1), T::Name(_)) => self.type_decl(),
            T::Name(w) if w == "newtype" && matches!(self.peek_nth(1), T::Name(_)) => {
                self.old_newtype();
                None
            }
            T::Name(_) if matches!(self.peek_nth(1), T::Assign | T::Colon) => self.value_decl(),
            _ => {
                let _ = self.expected("a declaration after `private`");
                self.skip_to_top_level();
                None
            }
        }
    }

    /// `name = expr` or `name: T = expr` at the top level.
    fn value_decl(&mut self) -> Option<Decl> {
        let start = self.span().start;
        let kind = self.simple_stmt();
        let span = self.since(start);
        match kind {
            StmtKind::Let {
                target: BindTarget::Name(name),
                ty,
                value,
                ..
            } => {
                let mut d = Self::empty_decl(DeclHead::Value, name.span, name);
                d.ret = ty;
                d.init = Some(value);
                d.span = span;
                Some(d)
            }
            StmtKind::Let { .. } => {
                self.error_at(span, "a top-level binding needs a name, not `_`");
                None
            }
            _ => None,
        }
    }

    /// `import a.b` or `from a.b import x, y`.
    fn import(&mut self) -> Option<Import> {
        let kw = self.bump();
        let start = kw.span.start;
        let is_from = matches!(kw.kind, T::Reserved("from"));
        let parsed = (|| -> PResult<ImportKind> {
            let path = self.mod_path()?;
            if !is_from {
                self.line_end()?;
                return Ok(ImportKind::Module(path));
            }
            if !matches!(self.peek(), T::Reserved("import")) {
                return Err(self.expected("`import` after the module name"));
            }
            self.bump();
            let mut names = Vec::new();
            let paren = self.eat(&T::LParen);
            loop {
                if paren && !names.is_empty() && self.at(&T::RParen) {
                    break; // a trailing comma
                }
                match self.peek().clone() {
                    T::Name(n) => {
                        let t = self.bump();
                        names.push(Ident {
                            name: n,
                            span: t.span,
                        });
                    }
                    T::Star => {
                        let span = self.span();
                        self.error_at(span, "`import *` isn't allowed; list the names you need");
                        return Err(Recover);
                    }
                    _ => return Err(self.expected("a name to import")),
                }
                if !self.eat(&T::Comma) {
                    break;
                }
            }
            if paren && !self.eat(&T::RParen) {
                return Err(self.expected("`,` or `)` in the import list"));
            }
            self.line_end()?;
            Ok(ImportKind::From { path, names })
        })();
        match parsed {
            Ok(kind) => Some(Import {
                kind,
                span: self.since(start),
            }),
            Err(Recover) => {
                self.skip_line();
                None
            }
        }
    }

    fn mod_path(&mut self) -> PResult<ModPath> {
        let mut parts = Vec::new();
        loop {
            match self.peek().clone() {
                T::Name(n) => {
                    let t = self.bump();
                    parts.push(Ident {
                        name: n,
                        span: t.span,
                    });
                }
                _ => return Err(self.expected("a module name")),
            }
            if !self.eat(&T::Dot) {
                break;
            }
        }
        let span = parts[0].span.to(parts[parts.len() - 1].span);
        Ok(ModPath { parts, span })
    }

    /// The name after a declaration's head word, or report `what` missing.
    fn decl_name(&mut self, what: &str) -> Option<Ident> {
        match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                Some(Ident {
                    name: n,
                    span: t.span,
                })
            }
            _ => {
                let _ = self.expected(what);
                None
            }
        }
    }

    /// `[T, U: Eq]` after a declaration name (the `[` is the next token).
    fn type_params(&mut self, decl: &mut Decl) -> PResult<()> {
        self.bump(); // `[`
        loop {
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a type parameter name, as in `[T]`"));
            };
            let t = self.bump();
            let name = Ident {
                name: n,
                span: t.span,
            };
            let bound = if self.eat(&T::Colon) {
                Some(self.type_expr()?)
            } else {
                None
            };
            let span = match &bound {
                Some(b) => name.span.to(b.span),
                None => name.span,
            };
            decl.type_params.push(TypeParam { name, bound, span });
            if self.eat(&T::Comma) {
                if self.at(&T::RBracket) {
                    break;
                }
                continue;
            }
            break;
        }
        if !self.eat(&T::RBracket) {
            return Err(self.expected("`,` or `]` in the type parameters"));
        }
        Ok(())
    }

    fn empty_decl(head: DeclHead, head_span: Span, name: Ident) -> Decl {
        Decl {
            head,
            head_span,
            name,
            type_params: Vec::new(),
            params: None,
            ret: None,
            raises: None,
            relation: None,
            value: None,
            init: None,
            private: None,
            body: None,
            members: Vec::new(),
            variants: Vec::new(),
            header_error: false,
            span: head_span,
        }
    }

    /// `def name(params) -> T:` + block, or `property name(self) -> T:` +
    /// block. `member`: inside a record, where the first parameter may be a
    /// bare `self` and a broken header skips just this member. Returns
    /// `None` only if there is no name to declare.
    fn def(&mut self, head: DeclHead, member: bool) -> Option<Decl> {
        let head_tok = self.bump();
        let start = head_tok.span.start;
        let what = match head {
            DeclHead::Property => "a property name after `property`",
            _ if member => "a method name after `def`",
            _ => "a function name after `def`",
        };
        let Some(name) = self.decl_name(what) else {
            if member {
                self.skip_stmt();
            } else {
                self.skip_to_top_level();
            }
            return None;
        };
        let mut decl = Self::empty_decl(head, head_tok.span, name);
        decl.params = Some(Vec::new());
        if self.header(&mut decl, member).is_err() {
            decl.header_error = true;
            if member {
                self.skip_stmt();
            } else {
                self.skip_to_top_level();
            }
        }
        decl.span = self.since(start);
        Some(decl)
    }

    fn header(&mut self, decl: &mut Decl, member: bool) -> PResult<()> {
        let what = match decl.head {
            DeclHead::Property => "property",
            _ if member => "method",
            _ => "function",
        };
        if self.at(&T::LBracket) {
            if member {
                return Err(self.error_here("generic methods aren't supported yet"));
            }
            self.type_params(decl)?;
        }
        self.expect(&T::LParen, &format!("`(` after the {what} name"))?;
        let params = decl.params.as_mut().unwrap();
        while !self.at(&T::RParen) {
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a parameter name"));
            };
            let name_tok = self.bump();
            let name = Ident {
                name: n.clone(),
                span: name_tok.span,
            };
            // A posting hook's parameter may be left without a type: it is
            // the contract's.
            if self.hooks == HookCtx::Posting && !self.at(&T::Colon) {
                params.push(Param {
                    span: name.span,
                    name,
                    ty: None,
                });
                if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                    return Err(self.expected("`,` or `)` in the parameter list"));
                }
                continue;
            }
            // A method's `self` is written without a type.
            if member
                && self.hooks == HookCtx::None
                && params.is_empty()
                && n == "self"
                && !self.at(&T::Colon)
            {
                params.push(Param {
                    span: name.span,
                    name,
                    ty: None,
                });
                if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                    return Err(self.expected("`,` or `)` in the parameter list"));
                }
                continue;
            }
            let ty = if self.eat(&T::Colon) {
                self.type_expr()?
            } else if matches!(self.peek(), T::Name(_) | T::None) {
                decl.header_error = true;
                let at = Span::point(self.file, name_tok.span.end);
                self.error_at(
                    at,
                    format!("expected `:` between parameter `{n}` and its type"),
                );
                self.type_expr()?
            } else {
                decl.header_error = true;
                // Part of the next line read as a parameter because the `(`
                // was never closed: not a parameter at all.
                if self.in_unclosed(name_tok.span.start) {
                    return Err(Recover);
                }
                self.error_at(
                    name_tok.span,
                    format!("parameter `{n}` needs a type annotation, as in `{n}: int`"),
                );
                TypeExpr {
                    kind: TypeExprKind::Error,
                    span: name_tok.span,
                }
            };
            params.push(Param {
                span: name.span.to(ty.span),
                name,
                ty: Some(ty),
            });
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the parameter list"));
            }
        }
        let rparen = self.bump();
        if self.eat(&T::Arrow) {
            decl.ret = Some(self.type_expr()?);
            if self.at(&T::Raises) {
                decl.raises = Some(self.raises_clause()?);
            }
        } else if self.hooks == HookCtx::Posting {
            // The return type is the contract's.
        } else if !decl.header_error {
            decl.header_error = true;
            let at = Span::point(self.file, rparen.span.end);
            self.error_at(
                at,
                format!("this {what} needs a return type after its parameters, as in `-> None`"),
            );
            // Whatever stands where the return type should be (`> int`,
            // `- int`, ...) is part of the same mistake: skip to the `:`.
            let body_next = self.at(&T::Newline) && self.peek_nth(1) == &T::Indent;
            if !self.at(&T::Colon) && !body_next && !self.skip_to_colon_on_line() {
                return Err(Recover);
            }
            // The missing `:` is part of the same mistake (`def f()` and
            // then the body): one diagnostic, then read the body.
            if body_next {
                decl.body = Some(self.block(&format!("after the {what} header")));
                return Ok(());
            }
        }
        let context = format!("after the {what} header");
        // A required hook in a contract has no body.
        if self.hooks == HookCtx::Contract
            && (self.at(&T::Eof) || (self.at(&T::Newline) && self.peek_nth(1) != &T::Indent))
        {
            return Ok(());
        }
        if self.colon_or_missing(&context)? {
            decl.body = Some(self.block(&context));
        }
        Ok(())
    }

    /// `record Name:` or `record Name implements Target:`, then an indented
    /// body of fields, methods and properties.
    fn record(&mut self) -> Option<Decl> {
        let head = self.bump();
        let start = head.span.start;
        let name = self.decl_name("a record name after `record`")?;
        let mut decl = Self::empty_decl(DeclHead::Record, head.span, name);
        if self.record_header(&mut decl).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(start);
        Some(decl)
    }

    fn record_header(&mut self, decl: &mut Decl) -> PResult<()> {
        if self.at(&T::LBracket) {
            self.type_params(decl)?;
        }
        if self.at(&T::LParen) {
            if matches!(self.peek_nth(1), T::Name(_)) && self.peek_nth(2) == &T::Colon {
                return Err(self.error_here(
                    "a record's fields go in its body, one per line, as in `id: str`",
                ));
            }
            if !decl.type_params.is_empty() {
                return Err(self.error_here("a generic record can't wrap a value yet"));
            }
            let open = self.bump();
            // Even when the type is broken, this is a record that wraps a
            // value, not one with fields.
            decl.value = Some(TypeExpr {
                kind: TypeExprKind::Error,
                span: open.span,
            });
            decl.value = Some(self.type_expr()?);
            if self.at(&T::Comma) {
                return Err(self.error_here(
                    "a record wraps exactly one value, as in `record InvoiceId(str)`; declare fields in its body, one per line",
                ));
            }
            self.expect(&T::RParen, "`)` after the wrapped type")?;
        }
        if matches!(self.peek(), T::Name(w) if w == "implements") {
            let word = self.bump();
            let target = self.type_expr()?;
            decl.relation = Some(Relation {
                span: word.span.to(target.span),
                word: Ident {
                    name: "implements".into(),
                    span: word.span,
                },
                target,
            });
        }
        // `record InvoiceId(str)`: no body.
        if decl.value.is_some() && !self.at(&T::Colon) {
            let body_next = self.at(&T::Newline) && self.peek_nth(1) == &T::Indent;
            if !body_next {
                return self.line_end();
            }
        }
        self.colon_or_missing("after the record header")?;
        if !self.at(&T::Newline) {
            return Err(self.error_here("the body of a record must start on a new, indented line"));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            let message = if decl.value.is_some() {
                "expected an indented record body of methods and properties (or no `:`)"
            } else {
                "expected an indented record body with at least one field"
            };
            self.error_at(span, message);
            // Nothing to skip: what follows is the next declaration.
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        let mut members = Vec::new();
        let nested = self.nested(|p| {
            p.members_until_dedent(&mut members);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        if let Some(base) = &decl.value {
            let base = &self.src[base.span.start..base.span.end];
            for m in &members {
                if let Member::Field(f) = m {
                    self.diags.push(
                        Diagnostic::error(
                            f.span,
                            format!("`{}` wraps one `{base}`, so it can't declare fields", decl.name.name),
                        )
                        .with_note("the wrapped value is `.value`; for more fields, declare a record with its fields in the body"),
                    );
                }
            }
            members.retain(|m| !matches!(m, Member::Field(_)));
        }
        decl.members = members;
        Ok(())
    }

    /// Record members until the `Dedent` closing the body, which is consumed.
    fn members_until_dedent(&mut self, members: &mut Vec<Member>) {
        loop {
            match self.peek().clone() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.members_until_dedent(members);
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(w) if w == "property" && matches!(self.peek_nth(1), T::Name(_)) => {
                    if let Some(d) = self.def(DeclHead::Property, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(w)
                    if w == "private"
                        && (self.peek_nth(1) == &T::Def
                            || matches!(self.peek_nth(1), T::Name(p) if p == "property")
                                && matches!(self.peek_nth(2), T::Name(_))) =>
                {
                    let kw = self.bump().span;
                    let head = if self.peek() == &T::Def {
                        DeclHead::Def
                    } else {
                        DeclHead::Property
                    };
                    if let Some(mut d) = self.def(head, true) {
                        d.private = Some(kw);
                        d.span = kw.to(d.span);
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(w)
                    if w == "private"
                        && matches!(self.peek_nth(1), T::Name(_))
                        && self.peek_nth(2) == &T::Colon =>
                {
                    let kw = self.bump().span;
                    if let Some(mut f) = self.field() {
                        f.private = Some(kw);
                        f.span = kw.to(f.span);
                        members.push(Member::Field(f));
                    }
                }
                T::Name(_) if self.peek_nth(1) == &T::Colon => {
                    if let Some(f) = self.field() {
                        members.push(Member::Field(f));
                    }
                }
                T::Name(n) if self.peek_nth(1) == &T::Assign => {
                    let span = self.span();
                    self.error_at(
                        span,
                        format!("a field needs a type, as in `{n}: int = ...`"),
                    );
                    self.skip_stmt();
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_stmt();
                }
                _ => {
                    let _ = self.error_here(
                        "expected a field (`name: type`), a method (`def`) or a `property` in the record body",
                    );
                    self.skip_stmt();
                }
            }
        }
    }

    /// `name: Type` or `name: Type = default`, through the end of the line.
    fn field(&mut self) -> Option<Field> {
        let T::Name(n) = self.peek().clone() else {
            unreachable!("field() is called at a name");
        };
        let t = self.bump();
        let name = Ident {
            name: n,
            span: t.span,
        };
        self.bump(); // `:`
        let ty = match self.type_expr() {
            Ok(ty) => ty,
            Err(Recover) => {
                self.skip_stmt();
                return Some(Field {
                    private: None,
                    span: self.since(name.span.start),
                    ty: TypeExpr {
                        kind: TypeExprKind::Error,
                        span: name.span,
                    },
                    name,
                    default: None,
                });
            }
        };
        let mut default = None;
        if self.eat(&T::Assign) {
            let at = self.span().start;
            match self.expr() {
                Ok(e) => default = Some(e),
                Err(Recover) => {
                    self.skip_stmt();
                    return Some(Field {
                        private: None,
                        span: self.since(name.span.start),
                        name,
                        ty,
                        default: Some(self.error_expr(at)),
                    });
                }
            }
        }
        let span = self.since(name.span.start);
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        Some(Field {
            private: None,
            name,
            ty,
            default,
            span,
        })
    }

    /// `contract C[T]:`, `module X implements C[A]:` or `posting X(Source):`,
    /// then an indented body of constants and hooks.
    fn hook_decl(&mut self) -> Option<Decl> {
        let head = self.bump();
        let start = head.span.start;
        let T::Name(word) = &head.kind else {
            unreachable!("hook_decl is called at a head word")
        };
        let (kind, ctx, what) = match word.as_str() {
            "contract" => (
                DeclHead::Contract,
                HookCtx::Contract,
                "a contract name after `contract`",
            ),
            "module" => (
                DeclHead::Module,
                HookCtx::Impl,
                "a module name after `module`",
            ),
            _ => (
                DeclHead::Posting,
                HookCtx::Posting,
                "a rule name after `posting`",
            ),
        };
        let name = self.decl_name(what)?;
        let mut decl = Self::empty_decl(kind, head.span, name);
        let saved = std::mem::replace(&mut self.hooks, ctx);
        if self.hook_header(&mut decl).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        self.hooks = saved;
        decl.span = self.since(start);
        Some(decl)
    }

    fn hook_header(&mut self, decl: &mut Decl) -> PResult<()> {
        let noun = decl.head.as_str();
        match decl.head {
            DeclHead::Contract => {
                if self.at(&T::LBracket) {
                    self.type_params(decl)?;
                }
            }
            DeclHead::Module => {
                if matches!(self.peek(), T::Name(w) if w == "implements") {
                    let word = self.bump();
                    let target = self.type_expr()?;
                    decl.relation = Some(Relation {
                        span: word.span.to(target.span),
                        word: Ident {
                            name: "implements".into(),
                            span: word.span,
                        },
                        target,
                    });
                } else {
                    return Err(self.expected(
                        "`implements` and a contract after the module name, as in `module X implements C[T]:`",
                    ));
                }
            }
            _ => {
                self.expect(&T::LParen, "`(` and the source type after the rule name")?;
                decl.value = Some(self.type_expr()?);
                if !self.eat(&T::RParen) {
                    return Err(self.expected("`)` after the source type"));
                }
            }
        }
        self.colon_or_missing(&format!("after the {noun} header"))?;
        if !self.at(&T::Newline) {
            return Err(self.error_here(format!(
                "the body of a {noun} must start on a new, indented line"
            )));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(span, format!("expected an indented {noun} body"));
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        let mut members = Vec::new();
        let nested = self.nested(|p| {
            p.hook_members_until_dedent(&mut members);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        if let Some(base) = &decl.value {
            let base = &self.src[base.span.start..base.span.end];
            for m in &members {
                if let Member::Field(f) = m {
                    self.diags.push(
                        Diagnostic::error(
                            f.span,
                            format!("`{}` wraps one `{base}`, so it can't declare fields", decl.name.name),
                        )
                        .with_note("the wrapped value is `.value`; for more fields, declare a record with its fields in the body"),
                    );
                }
            }
            members.retain(|m| !matches!(m, Member::Field(_)));
        }
        decl.members = members;
        Ok(())
    }

    /// Constants and hooks until the `Dedent` closing the body, which is
    /// consumed.
    fn hook_members_until_dedent(&mut self, members: &mut Vec<Member>) {
        let in_contract = self.hooks == HookCtx::Contract;
        loop {
            match self.peek().clone() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.hook_members_until_dedent(members);
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(_) if in_contract && self.peek_nth(1) == &T::Colon => {
                    if let Some(f) = self.field() {
                        members.push(Member::Field(f));
                    }
                }
                T::Name(_) if !in_contract && self.peek_nth(1) == &T::Assign => {
                    if let Some(c) = self.constant() {
                        members.push(Member::Const(c));
                    }
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_stmt();
                }
                _ => {
                    let _ = self.error_here(if in_contract {
                        "expected a required constant (`id: str`) or a hook (`def`) in the contract body"
                    } else {
                        "expected a constant (`id = \"...\"`) or a hook (`def`) in the body"
                    });
                    self.skip_stmt();
                }
            }
        }
    }

    /// `name = expr`, through the end of the line.
    fn constant(&mut self) -> Option<Const> {
        let T::Name(n) = self.peek().clone() else {
            unreachable!("constant() is called at a name");
        };
        let t = self.bump();
        let name = Ident {
            name: n,
            span: t.span,
        };
        self.bump(); // `=`
        let at = self.span().start;
        let value = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                let value = self.error_expr(at);
                let span = self.since(name.span.start);
                return Some(Const { name, value, span });
            }
        };
        let span = self.since(name.span.start);
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        Some(Const { name, value, span })
    }

    /// `enum Name:` or `enum Name implements Target:`, then an indented
    /// body of variants.
    fn enum_decl(&mut self) -> Option<Decl> {
        let head = self.bump();
        let start = head.span.start;
        let name = self.decl_name("an enum name after `enum`")?;
        let mut decl = Self::empty_decl(DeclHead::Enum, head.span, name);
        if self.enum_header(&mut decl).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(start);
        Some(decl)
    }

    fn enum_header(&mut self, decl: &mut Decl) -> PResult<()> {
        if self.at(&T::LBracket) {
            self.type_params(decl)?;
        }
        if self.at(&T::LParen) {
            return Err(self.error_here("enums with values aren't supported yet"));
        }
        if matches!(self.peek(), T::Name(w) if w == "implements") {
            let word = self.bump();
            let target = self.type_expr()?;
            decl.relation = Some(Relation {
                span: word.span.to(target.span),
                word: Ident {
                    name: "implements".into(),
                    span: word.span,
                },
                target,
            });
        }
        self.colon_or_missing("after the enum header")?;
        if !self.at(&T::Newline) {
            return Err(self.error_here("the body of an enum must start on a new, indented line"));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(
                span,
                "expected an indented enum body with at least one case",
            );
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        let mut variants = Vec::new();
        let nested = self.nested(|p| {
            p.variants_until_dedent(&mut variants);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        decl.variants = variants;
        Ok(())
    }

    /// Enum variants until the `Dedent` closing the body, which is consumed.
    fn variants_until_dedent(&mut self, variants: &mut Vec<Variant>) {
        loop {
            match self.peek().clone() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.variants_until_dedent(variants);
                }
                T::Name(_) => {
                    if let Some(v) = self.variant() {
                        variants.push(v);
                    }
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_stmt();
                }
                _ => {
                    let _ = self.error_here(
                        "expected a case of the enum, such as `Empty` or `Circle(radius: float)`",
                    );
                    self.skip_stmt();
                }
            }
        }
    }

    /// `Name` or `Name(field: Type, ...)`, through the end of the line.
    fn variant(&mut self) -> Option<Variant> {
        let T::Name(n) = self.peek().clone() else {
            unreachable!("variant() is called at a name");
        };
        let t = self.bump();
        let name = Ident {
            name: n,
            span: t.span,
        };
        let mut fields = Vec::new();
        let mut parens = false;
        if self.at(&T::LParen) {
            parens = true;
            self.bump();
            let parsed = (|| -> PResult<()> {
                while !self.at(&T::RParen) {
                    let T::Name(fname) = self.peek().clone() else {
                        return Err(self.expected("a field name"));
                    };
                    let ft = self.bump();
                    let fname = Ident {
                        name: fname,
                        span: ft.span,
                    };
                    if !self.at(&T::Colon) {
                        return Err(self.expected(&format!(
                            "`:` and a type after the field name, as in `{}: int`",
                            fname.name
                        )));
                    }
                    self.bump();
                    let ty = self.type_expr()?;
                    fields.push(Field {
                        private: None,
                        span: fname.span.to(ty.span),
                        name: fname,
                        ty,
                        default: None,
                    });
                    if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                        return Err(self.expected("`,` or `)` in the case's fields"));
                    }
                }
                self.bump();
                Ok(())
            })();
            if parsed.is_err() {
                self.skip_stmt();
                return Some(Variant {
                    span: self.since(name.span.start),
                    name,
                    fields,
                    parens,
                    broken: true,
                });
            }
        }
        let span = self.since(name.span.start);
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        Some(Variant {
            name,
            fields,
            parens,
            broken: false,
            span,
        })
    }

    /// `type Name = Type`, through the end of the line.
    fn type_decl(&mut self) -> Option<Decl> {
        let head_tok = self.bump();
        let name = self.decl_name("a type name after `type`")?;
        let mut decl = Self::empty_decl(DeclHead::Type, head_tok.span, name);
        let parsed = (|| {
            if self.at(&T::LBracket) {
                return Err(self.error_here("generic type declarations aren't supported yet"));
            }
            self.expect(
                &T::Assign,
                "`=` after the type name, as in `type Name = str`",
            )?;
            decl.value = Some(self.type_expr()?);
            self.line_end()
        })();
        if parsed.is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        decl.span = self.since(head_tok.span.start);
        Some(decl)
    }

    /// Expect the `:` that opens a block. If it is missing but the next line
    /// is indented, report it once and carry on as if it were there.
    fn colon_or_missing(&mut self, context: &str) -> PResult<bool> {
        self.colon_was_missing = false;
        if self.eat(&T::Colon) {
            return Ok(true);
        }
        if self.at(&T::Newline) && self.peek_nth(1) == &T::Indent {
            let _ = self.error_here(format!("expected `:` {context}"));
            self.colon_was_missing = true;
            return Ok(true);
        }
        Err(self.expected(&format!("`:` {context}")))
    }

    // ----- types --------------------------------------------------------

    fn type_expr(&mut self) -> PResult<TypeExpr> {
        let first = self.type_atom()?;
        if !self.at(&T::Pipe) {
            return Ok(first);
        }
        let start = first.span.start;
        let mut parts = vec![first];
        while self.eat(&T::Pipe) {
            parts.push(self.type_atom()?);
        }
        Ok(TypeExpr {
            kind: TypeExprKind::Union(parts),
            span: self.since(start),
        })
    }

    /// `raises E1 | E2`: the keyword is the current token.
    fn raises_clause(&mut self) -> PResult<Raises> {
        let kw = self.bump();
        let ty = self.type_expr()?;
        let types = match ty.kind {
            TypeExprKind::Union(parts) => parts,
            _ => vec![ty],
        };
        Ok(Raises {
            types,
            span: self.since(kw.span.start),
        })
    }

    /// The type arguments after an opening `[`, through the closing `]`.
    fn type_arg_list(&mut self) -> PResult<Vec<TypeExpr>> {
        let mut args = Vec::new();
        loop {
            args.push(self.type_expr()?);
            if !self.eat(&T::Comma) {
                break;
            }
            if self.at(&T::RBracket) {
                break;
            }
        }
        self.expect(&T::RBracket, "`]` after the type arguments")?;
        Ok(args)
    }

    fn type_atom(&mut self) -> PResult<TypeExpr> {
        match self.peek().clone() {
            T::None => {
                let t = self.bump();
                Ok(TypeExpr {
                    kind: TypeExprKind::None,
                    span: t.span,
                })
            }
            T::Name(n) => {
                let t = self.bump();
                let name = Ident {
                    name: n,
                    span: t.span,
                };
                let mut args = Vec::new();
                if self.eat(&T::LBracket) {
                    args = self.type_arg_list()?;
                }
                Ok(TypeExpr {
                    kind: TypeExprKind::Name { name, args },
                    span: self.since(t.span.start),
                })
            }
            T::Fn => self.nested(|p| p.fn_type()),
            T::LParen => {
                let open = self.bump();
                let inner = self.nested(|p| p.type_expr())?;
                self.expect(&T::RParen, "`)` after the parenthesized type")?;
                Ok(TypeExpr {
                    kind: TypeExprKind::Paren(Box::new(inner)),
                    span: self.since(open.span.start),
                })
            }
            _ => Err(self.expected("a type")),
        }
    }

    /// `fn(A, B) -> R raises E`: the `fn` is the current token. The result
    /// is a full type, so `| None` belongs to it, and `raises` goes to the
    /// nearest `fn`.
    fn fn_type(&mut self) -> PResult<TypeExpr> {
        let fn_tok = self.bump();
        self.expect(&T::LParen, "`(` after `fn` in a function type")?;
        let mut params = Vec::new();
        while !self.at(&T::RParen) {
            params.push(self.type_expr()?);
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the function type"));
            }
        }
        self.bump();
        self.expect(
            &T::Arrow,
            "`->` and a result type after `fn(...)`, as in `fn(int) -> int`",
        )?;
        let ret = self.type_expr()?;
        let raises = if self.at(&T::Raises) {
            Some(self.raises_clause()?)
        } else {
            None
        };
        Ok(TypeExpr {
            kind: TypeExprKind::Fn {
                params,
                ret: Box::new(ret),
                raises,
            },
            span: self.since(fn_tok.span.start),
        })
    }

    /// `fn(x, y: T) -> R => body`: the `fn` is the current token.
    fn lambda(&mut self) -> PResult<Expr> {
        let fn_tok = self.bump();
        self.expect(&T::LParen, "`(` after `fn`")?;
        let mut params = Vec::new();
        while !self.at(&T::RParen) {
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a parameter name"));
            };
            let name_tok = self.bump();
            let name = Ident {
                name: n,
                span: name_tok.span,
            };
            let ty = if self.eat(&T::Colon) {
                Some(self.type_expr()?)
            } else {
                None
            };
            params.push(Param {
                span: self.since(name.span.start),
                name,
                ty,
            });
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the parameter list"));
            }
        }
        self.bump();
        let mut ret = None;
        if self.at(&T::Arrow) {
            if self.fat_arrow_follows() {
                self.bump();
                ret = Some(self.type_expr()?);
                if self.at(&T::Raises) {
                    let r = self.raises_clause()?;
                    if !self.line_has_lexer_error() && !self.in_unclosed(r.span.start) {
                        self.diags.push(
                            Diagnostic::error(
                                r.span,
                                "a lambda's `raises` is inferred from its body",
                            )
                            .with_primary_label("remove this"),
                        );
                    }
                }
            } else {
                let arrow = self.bump();
                if !self.line_has_lexer_error() && !self.in_unclosed(arrow.span.start) {
                    self.diags.push(
                        Diagnostic::error(arrow.span, "a lambda's body comes after `=>`, not `->`")
                            .with_primary_label("write `=>` here")
                            .with_note(
                                "`->` comes before a return type, as in `fn(x: int) -> int => x + 1`",
                            ),
                    );
                }
                let body = self.expr()?;
                return Ok(Expr {
                    span: fn_tok.span.to(body.span),
                    kind: ExprKind::Lambda(Box::new(Lambda {
                        params,
                        ret: None,
                        body,
                        fn_span: fn_tok.span,
                    })),
                });
            }
        }
        self.expect(&T::FatArrow, "`=>` and the body of the lambda")?;
        let body = self.expr()?;
        Ok(Expr {
            span: fn_tok.span.to(body.span),
            kind: ExprKind::Lambda(Box::new(Lambda {
                params,
                ret,
                body,
                fn_span: fn_tok.span,
            })),
        })
    }

    /// With the current token a `->` after a lambda's parameters: whether a
    /// `=>` follows on this expression's level (so a return type is there).
    fn fat_arrow_follows(&self) -> bool {
        let mut depth = 0usize;
        let mut i = self.pos + 1;
        while let Some(t) = self.tokens.get(i) {
            match &t.kind {
                T::FatArrow if depth == 0 => return true,
                T::LParen | T::LBracket | T::LBrace => depth += 1,
                T::RParen | T::RBracket | T::RBrace => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                T::Comma if depth == 0 => return false,
                T::Newline | T::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    // ----- blocks and statements ----------------------------------------

    /// Parse an indented block; the `:` has been consumed (or reported
    /// missing). Always returns a block; errors are reported inside.
    fn block(&mut self, context: &str) -> Block {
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
    fn skip_rest_of_block(&mut self) {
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
    fn stmts_until_dedent(&mut self, stmts: &mut Vec<Stmt>) {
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
    fn stmt(&mut self, after_error: bool) -> Stmt {
        let start = self.span().start;
        let kind = match self.peek().clone() {
            T::Pass => {
                self.bump();
                self.line_end_or_skip(StmtKind::Pass)
            }
            T::Return => self.return_stmt(),
            T::Raise => self.raise_stmt(),
            T::Try => self.try_stmt(),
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
    fn line_end_or_skip(&mut self, kind: StmtKind) -> StmtKind {
        match self.line_end() {
            Ok(()) => kind,
            Err(Recover) => {
                self.skip_stmt();
                StmtKind::Error
            }
        }
    }

    fn line_end(&mut self) -> PResult<()> {
        match self.peek() {
            T::Newline => {
                self.bump();
                Ok(())
            }
            T::Dedent | T::Eof => Ok(()),
            _ => Err(self.expected("the end of the line")),
        }
    }

    fn error_expr(&self, at: usize) -> Expr {
        Expr {
            kind: ExprKind::Error,
            span: self.sp(at, self.prev_end.max(at)),
        }
    }

    fn return_stmt(&mut self) -> StmtKind {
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

    fn raise_stmt(&mut self) -> StmtKind {
        self.bump();
        if self.at_line_end() {
            self.eat(&T::Newline);
            return StmtKind::Raise(None);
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
                    return StmtKind::Raise(Some(e));
                }
                self.line_end_or_skip(StmtKind::Raise(Some(e)))
            }
            Err(Recover) => {
                self.skip_stmt();
                StmtKind::Raise(Some(self.error_expr(at)))
            }
        }
    }

    /// `try:` block, then one or more `except` arms.
    fn try_stmt(&mut self) -> StmtKind {
        let try_tok = self.bump();
        if self.colon_or_missing("after `try`").is_err() {
            self.skip_stmt();
            return StmtKind::Error;
        }
        let body = self.block("after `try`");
        let mut arms = Vec::new();
        while self.at(&T::Except) {
            arms.push(self.except_arm());
        }
        if arms.is_empty() {
            // A missing body has been reported; one mistake, one report.
            let body_missing = matches!(body.stmts.as_slice(), [s] if s.kind == StmtKind::Error);
            if !body_missing {
                self.error_at(try_tok.span, "`try` needs at least one `except` clause");
            }
            return StmtKind::Error;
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
        StmtKind::Try {
            body,
            arms,
            try_span: try_tok.span,
        }
    }

    /// `except [pattern [if guard]]:` and its body (a block, or one
    /// statement on the same line).
    fn except_arm(&mut self) -> ExceptArm {
        let start = self.bump().span.start;
        let failed = |p: &mut Self, pattern: Option<Pattern>| {
            let at = p.prev_end;
            p.skip_stmt();
            let span = p.sp(at, at);
            ExceptArm {
                pattern,
                guard: None,
                body: Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Error,
                        span,
                    }],
                    span,
                },
                span: p.since(start),
            }
        };
        let mut pattern = None;
        if !self.at(&T::Colon) && !self.at(&T::If) {
            match self.nested(|p| p.pattern()) {
                Ok(p) => pattern = Some(p),
                Err(Recover) => {
                    let at = self.prev_end;
                    if !self.skip_to_colon_on_line() {
                        return failed(
                            self,
                            Some(Pattern {
                                kind: PatternKind::Error,
                                span: Span::point(self.file, at),
                            }),
                        );
                    }
                    pattern = Some(Pattern {
                        kind: PatternKind::Error,
                        span: self.sp(at, self.span().start),
                    });
                }
            }
        }
        let mut guard = None;
        if self.eat(&T::If) {
            let at = self.span().start;
            guard = Some(match self.expr() {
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
            let span = stmt.span;
            Block {
                stmts: vec![stmt],
                span,
            }
        };
        ExceptArm {
            pattern,
            guard,
            body,
            span: self.since(start),
        }
    }

    fn simple_stmt(&mut self) -> StmtKind {
        let lhs = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                return StmtKind::Error;
            }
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

    /// `except [name]:` followed by an indented block, or by one simple
    /// statement on the same line. Consumes the line end. Reports and
    /// recovers (returning `None`) on a malformed clause.
    fn except_clause(&mut self) -> Option<Box<Except>> {
        let kw = self.bump();
        let binding = match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                Some(Ident {
                    name: n,
                    span: t.span,
                })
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
            let span = stmt.span;
            Block {
                stmts: vec![stmt],
                span,
            }
        };
        let span = self.since(kw.span.start);
        Some(Box::new(Except {
            binding,
            block,
            span,
        }))
    }

    fn bind_target(&mut self, lhs: &Expr) -> Option<BindTarget> {
        match &lhs.kind {
            ExprKind::Name(n) if n == "_" => Some(BindTarget::Discard(lhs.span)),
            ExprKind::Name(n) => Some(BindTarget::Name(Ident {
                name: n.clone(),
                span: lhs.span,
            })),
            ExprKind::Error => None,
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
    fn cond_block(&mut self, start: usize, context: &str) -> CondBlock {
        let cond_at = self.span().start;
        let cond = match self.expr() {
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
    fn failed_branch(&mut self, start: usize) -> CondBlock {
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

    fn if_stmt(&mut self) -> StmtKind {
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

    // ----- match and patterns ---------------------------------------------

    /// Whether the current `match` name starts a `match` statement rather
    /// than being an ordinary name: something expression-like follows it
    /// and the line ends with `:`.
    fn at_match_stmt(&self) -> bool {
        if matches!(
            self.peek_nth(1),
            T::Assign
                | T::Colon
                | T::Dot
                | T::AugAssign(_)
                | T::Newline
                | T::Eof
                | T::Dedent
                | T::Comma
                | T::RParen
        ) {
            return false;
        }
        let mut i = self.pos;
        let mut last = &T::Eof;
        while i < self.tokens.len() {
            let k = &self.tokens[i].kind;
            if matches!(k, T::Newline | T::Eof) {
                break;
            }
            last = k;
            i += 1;
        }
        if *last == T::Colon {
            return true;
        }
        // `match x` with the `:` forgotten, but `case` arms underneath.
        matches!(
            (
                self.tokens.get(i),
                self.tokens.get(i + 1),
                self.tokens.get(i + 2)
            ),
            (Some(a), Some(b), Some(c))
                if a.kind == T::Newline
                    && b.kind == T::Indent
                    && matches!(&c.kind, T::Name(w) if w == "case")
        )
    }

    fn match_stmt(&mut self) -> StmtKind {
        let start = self.bump().span.start;
        let at = self.span().start;
        let scrutinee = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                if self.skip_to_colon_on_line() {
                    self.error_expr(at)
                } else {
                    self.skip_stmt();
                    return StmtKind::Error;
                }
            }
        };
        if self.colon_or_missing("after the `match` subject").is_err() {
            self.skip_stmt();
            return StmtKind::Error;
        }
        let scrutinee = if self.colon_was_missing {
            Expr {
                kind: ExprKind::Error,
                span: scrutinee.span,
            }
        } else {
            scrutinee
        };
        if !self.at(&T::Newline) {
            let _ = self.error_here("the `case` arms must start on a new, indented line");
            self.skip_line();
        } else {
            self.bump();
        }
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(span, "expected indented `case` arms after `match`");
            return StmtKind::Error;
        }
        self.bump();
        let mut arms = Vec::new();
        let nested = self.nested(|p| {
            p.arms_until_dedent(&mut arms);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        let _ = start;
        StmtKind::Match { scrutinee, arms }
    }

    fn arms_until_dedent(&mut self, arms: &mut Vec<MatchArm>) {
        loop {
            match self.peek().clone() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.arms_until_dedent(arms);
                }
                T::Name(w) if w == "case" => arms.push(self.arm()),
                _ => {
                    let _ = self
                        .error_here("expected `case` here: a `match` contains only `case` arms");
                    self.skip_stmt();
                }
            }
        }
    }

    fn arm(&mut self) -> MatchArm {
        let start = self.bump().span.start;
        let pattern = match self.nested(|p| p.pattern()) {
            Ok(p) => p,
            Err(Recover) => {
                let at = self.prev_end;
                let span = self.sp(at, at);
                if !self.skip_to_colon_on_line() {
                    self.skip_stmt();
                    return MatchArm {
                        pattern: Pattern {
                            kind: PatternKind::Error,
                            span,
                        },
                        guard: None,
                        body: Block {
                            stmts: vec![Stmt {
                                kind: StmtKind::Error,
                                span,
                            }],
                            span,
                        },
                        span: self.since(start),
                    };
                }
                Pattern {
                    kind: PatternKind::Error,
                    span: self.sp(at, self.span().start),
                }
            }
        };
        let mut guard = None;
        if self.at(&T::If) {
            self.bump();
            let at = self.span().start;
            guard = Some(match self.expr() {
                Ok(e) => e,
                Err(Recover) => {
                    if self.skip_to_colon_on_line() {
                        self.error_expr(at)
                    } else {
                        self.skip_stmt();
                        return MatchArm {
                            pattern,
                            guard: None,
                            body: Block {
                                stmts: vec![Stmt {
                                    kind: StmtKind::Error,
                                    span: self.sp(at, at),
                                }],
                                span: self.sp(at, at),
                            },
                            span: self.since(start),
                        };
                    }
                }
            });
        }
        let colon = self.colon_or_missing("after the `case` pattern");
        // A lone capitalized name may be a half-typed case; anything else
        // keeps the names it binds.
        let lone_ctor = matches!(
            &pattern.kind,
            PatternKind::Ctor {
                args: None,
                targs: None,
                ..
            }
        );
        // A lone lowercase name may be the start of a longer one, which the
        // lines below it use: they are dropped, not checked against `f`.
        let half_typed_binding = self.colon_was_missing
            && matches!(&pattern.kind, PatternKind::Binding(_))
            && guard.is_none();
        let pattern = if self.colon_was_missing && lone_ctor {
            Pattern {
                kind: PatternKind::Error,
                span: pattern.span,
            }
        } else {
            pattern
        };
        let body = match colon {
            Ok(_) if half_typed_binding => {
                let before = self.diags.len();
                let at = self.span().start;
                let _ = self.block("after the `case` pattern");
                self.diags.truncate(before);
                let span = self.sp(at, at);
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Error,
                        span,
                    }],
                    span,
                }
            }
            Ok(_) => self.block("after the `case` pattern"),
            Err(Recover) => {
                let at = self.prev_end;
                self.skip_stmt();
                let span = self.sp(at, at);
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Error,
                        span,
                    }],
                    span,
                }
            }
        };
        MatchArm {
            pattern,
            guard,
            body,
            span: self.since(start),
        }
    }

    /// `closed_pattern ('|' closed_pattern)* ['as' name]`
    fn pattern(&mut self) -> PResult<Pattern> {
        let first = self.closed_pattern()?;
        let start = first.span.start;
        let mut pat = first;
        if self.at(&T::Pipe) {
            let mut alts = vec![pat];
            while self.eat(&T::Pipe) {
                alts.push(self.closed_pattern()?);
            }
            pat = Pattern {
                kind: PatternKind::Or(alts),
                span: self.since(start),
            };
        }
        if matches!(self.peek(), T::Reserved("as")) {
            self.bump();
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a name after `as`"));
            };
            let t = self.bump();
            pat = Pattern {
                kind: PatternKind::As {
                    pat: Box::new(pat),
                    name: Ident {
                        name: n,
                        span: t.span,
                    },
                },
                span: self.since(start),
            };
        }
        Ok(pat)
    }

    fn closed_pattern(&mut self) -> PResult<Pattern> {
        let span = self.span();
        let kind = match self.peek().clone() {
            T::Int(v) => PatternKind::Literal(Literal::Int(v)),
            T::Float(v) => PatternKind::Literal(Literal::Float(v)),
            T::Str(s) => PatternKind::Literal(Literal::Str(s)),
            T::True => PatternKind::Literal(Literal::Bool(true)),
            T::False => PatternKind::Literal(Literal::Bool(false)),
            T::None => PatternKind::None,
            T::Minus => {
                self.bump();
                let kind = match self.peek().clone() {
                    T::Int(v) => PatternKind::Literal(Literal::Int(-v)),
                    T::IntMinMagnitude => PatternKind::Literal(Literal::Int(i64::MIN)),
                    T::Float(v) => PatternKind::Literal(Literal::Float(-v)),
                    _ => return Err(self.expected("a number after `-` in a pattern")),
                };
                self.bump();
                return Ok(Pattern {
                    kind,
                    span: self.since(span.start),
                });
            }
            T::Name(n) if n == "_" => PatternKind::Wildcard,
            T::Name(n) if self.peek_nth(1) == &T::Dot => {
                // `Shape.Circle(...)`: constructors are unqualified in
                // patterns.
                let _ = n;
                self.bump();
                self.bump();
                let T::Name(last) = self.peek().clone() else {
                    return Err(self.expected("a case name after `.`"));
                };
                let span_all = self.sp(span.start, self.span().end);
                self.error_at(
                    span_all,
                    format!("patterns name cases without the enum: write `{last}`"),
                );
                let t = self.bump();
                let name = Ident {
                    name: last,
                    span: t.span,
                };
                let args = if self.at(&T::LParen) {
                    self.bump();
                    Some(self.nested(|p| p.pattern_args())?)
                } else {
                    None
                };
                return Ok(Pattern {
                    kind: PatternKind::Ctor {
                        name,
                        targs: None,
                        args,
                    },
                    span: self.since(span.start),
                });
            }
            T::Name(n) if n.starts_with(|c: char| c.is_uppercase()) => {
                self.bump();
                let name = Ident { name: n, span };
                let targs = if self.eat(&T::LBracket) {
                    Some(self.type_arg_list()?)
                } else {
                    None
                };
                let args = if self.at(&T::LParen) {
                    self.bump();
                    Some(self.nested(|p| p.pattern_args())?)
                } else {
                    None
                };
                return Ok(Pattern {
                    kind: PatternKind::Ctor { name, targs, args },
                    span: self.since(span.start),
                });
            }
            T::Name(n) => PatternKind::Binding(Ident { name: n, span }),
            T::LParen => {
                self.bump();
                if self.at(&T::RParen) {
                    return Err(self.error_here("tuple patterns need at least one element"));
                }
                let first = self.nested(|p| p.pattern())?;
                if self.at(&T::Comma) {
                    let mut items = vec![first];
                    while self.eat(&T::Comma) {
                        if self.at(&T::RParen) {
                            break;
                        }
                        items.push(self.nested(|p| p.pattern())?);
                    }
                    self.expect(&T::RParen, "`,` or `)` in the tuple pattern")?;
                    return Ok(Pattern {
                        kind: PatternKind::Tuple(items),
                        span: self.since(span.start),
                    });
                }
                self.expect(&T::RParen, "`)`")?;
                return Ok(Pattern {
                    kind: PatternKind::Paren(Box::new(first)),
                    span: self.since(span.start),
                });
            }
            T::LBracket => {
                self.bump();
                let mut items: Vec<Pattern> = Vec::new();
                let mut rest: Option<ListRest> = None;
                while !self.at(&T::RBracket) {
                    if self.at(&T::Star) {
                        let star = self.bump();
                        let name = match self.peek().clone() {
                            T::Name(n) if n == "_" => {
                                self.bump();
                                None
                            }
                            T::Name(n) => {
                                let t = self.bump();
                                Some(Ident {
                                    name: n,
                                    span: t.span,
                                })
                            }
                            _ => return Err(self.expected("a name or `_` after `*`")),
                        };
                        let r = ListRest {
                            name,
                            span: self.since(star.span.start),
                        };
                        if rest.is_some() {
                            self.error_at(r.span, "a list pattern can have only one `*` item");
                        } else {
                            rest = Some(r);
                        }
                        if !self.at(&T::RBracket) {
                            if self.at(&T::Comma) {
                                self.bump();
                                if !self.at(&T::RBracket) {
                                    return Err(self.error_here(
                                        "the `*` item must come last in a list pattern",
                                    ));
                                }
                            } else {
                                return Err(self.expected("`]` after the `*` item"));
                            }
                        }
                        break;
                    }
                    items.push(self.nested(|p| p.pattern())?);
                    if !self.eat(&T::Comma) && !self.at(&T::RBracket) {
                        return Err(self.expected("`,` or `]` in the list pattern"));
                    }
                }
                self.expect(&T::RBracket, "`]`")?;
                return Ok(Pattern {
                    kind: PatternKind::List { items, rest },
                    span: self.since(span.start),
                });
            }
            T::Reserved(w) => {
                self.error_at(span, reserved_message(w));
                return Err(Recover);
            }
            _ => return Err(self.expected("a pattern")),
        };
        self.bump();
        Ok(Pattern { kind, span })
    }

    /// Sub-patterns after `(`, through the closing `)`.
    fn pattern_args(&mut self) -> PResult<Vec<PatArg>> {
        let mut args: Vec<PatArg> = Vec::new();
        let mut reported_order = false;
        while !self.at(&T::RParen) {
            let start = self.span().start;
            let arg = if let (T::Name(n), T::Assign) = (self.peek().clone(), self.peek_nth(1)) {
                let t = self.bump();
                self.bump();
                let pat = self.pattern()?;
                PatArg {
                    name: Some(Ident {
                        name: n,
                        span: t.span,
                    }),
                    span: self.since(start),
                    pat,
                }
            } else {
                let pat = self.pattern()?;
                if !reported_order && args.iter().any(|a| a.name.is_some()) {
                    reported_order = true;
                    self.error_at(pat.span, "positional patterns must come before named ones");
                }
                PatArg {
                    name: None,
                    span: pat.span,
                    pat,
                }
            };
            args.push(arg);
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the pattern"));
            }
        }
        self.bump();
        Ok(args)
    }

    // ----- expressions --------------------------------------------------

    fn expr(&mut self) -> PResult<Expr> {
        if self.at(&T::Fn) {
            return self.nested(|p| p.lambda());
        }
        let then = self.or_expr()?;
        if !self.at(&T::If) {
            return Ok(then);
        }
        self.bump();
        let cond = self.or_expr()?;
        if !self.eat(&T::Else) {
            return Err(
                self.expected("`else` in the conditional expression `a if condition else b`")
            );
        }
        let otherwise = self.nested(|p| p.expr())?;
        let span = then.span.to(otherwise.span);
        Ok(Expr {
            kind: ExprKind::Cond {
                then: Box::new(then),
                cond: Box::new(cond),
                otherwise: Box::new(otherwise),
            },
            span,
        })
    }

    fn binary(lhs: Expr, op: BinOp, op_span: Span, rhs: Expr) -> Expr {
        let span = lhs.span.to(rhs.span);
        Expr {
            kind: ExprKind::Binary {
                op,
                op_span,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            span,
        }
    }

    fn or_expr(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.and_expr()?;
            while p.at(&T::Or) {
                p.deeper()?;
                let op = p.bump().span;
                let rhs = p.and_expr()?;
                lhs = Self::binary(lhs, BinOp::Or, op, rhs);
            }
            Ok(lhs)
        })
    }

    fn and_expr(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.not_expr()?;
            while p.at(&T::And) {
                p.deeper()?;
                let op = p.bump().span;
                let rhs = p.not_expr()?;
                lhs = Self::binary(lhs, BinOp::And, op, rhs);
            }
            Ok(lhs)
        })
    }

    fn not_expr(&mut self) -> PResult<Expr> {
        if !self.at(&T::Not) {
            return self.comparison();
        }
        let op_span = self.bump().span;
        let operand = self.nested(|p| p.not_expr())?;
        Ok(Expr {
            span: op_span.to(operand.span),
            kind: ExprKind::Unary {
                op: UnaryOp::Not,
                op_span,
                operand: Box::new(operand),
            },
        })
    }

    /// If the current token is a comparison operator, consume it.
    fn comparison_op(&mut self) -> Option<(BinOp, Span)> {
        let op = match self.peek() {
            T::EqEq => BinOp::Eq,
            T::NotEq => BinOp::NotEq,
            T::Lt => BinOp::Lt,
            T::LtEq => BinOp::LtEq,
            T::Gt => BinOp::Gt,
            T::GtEq => BinOp::GtEq,
            T::Is => BinOp::Is,
            T::In => BinOp::In,
            T::Not if *self.peek_nth(1) == T::In => {
                let not = self.bump().span;
                let inn = self.bump().span;
                return Some((BinOp::NotIn, not.to(inn)));
            }
            _ => return None,
        };
        let span = self.bump().span;
        if op == BinOp::Is && self.at(&T::Not) {
            let not = self.bump().span;
            return Some((BinOp::IsNot, span.to(not)));
        }
        Some((op, span))
    }

    fn comparison(&mut self) -> PResult<Expr> {
        let lhs = self.additive()?;
        let Some((op, op_span)) = self.comparison_op() else {
            return Ok(lhs);
        };
        let rhs = self.additive()?;
        if let Some((op2, span2)) = self.comparison_op() {
            let snippet = |e: &Expr| self.src[e.span.start..e.span.end].to_string();
            let (a, b) = (snippet(&lhs), snippet(&rhs));
            let (o1, o2) = (op.as_str(), op2.as_str());
            let note = match self.additive() {
                Ok(c) if !(a.clone() + &b + &snippet(&c)).contains('\n') => {
                    let c = snippet(&c);
                    format!("write `{a} {o1} {b} and {b} {o2} {c}`")
                }
                _ => format!("join two comparisons with `and`, as in `a {o1} b and b {o2} c`"),
            };
            self.diags
                .push(Diagnostic::error(span2, "comparisons can't be chained").with_note(note));
            return Err(Recover);
        }
        Ok(Self::binary(lhs, op, op_span, rhs))
    }

    fn additive(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.multiplicative()?;
            loop {
                let op = match p.peek() {
                    T::Plus => BinOp::Add,
                    T::Minus => BinOp::Sub,
                    _ => return Ok(lhs),
                };
                p.deeper()?;
                let op_span = p.bump().span;
                let rhs = p.multiplicative()?;
                lhs = Self::binary(lhs, op, op_span, rhs);
            }
        })
    }

    fn multiplicative(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.unary()?;
            loop {
                let op = match p.peek() {
                    T::Star => BinOp::Mul,
                    T::Slash => BinOp::Div,
                    T::SlashSlash => BinOp::FloorDiv,
                    T::Percent => BinOp::Mod,
                    _ => return Ok(lhs),
                };
                p.deeper()?;
                let op_span = p.bump().span;
                let rhs = p.unary()?;
                lhs = Self::binary(lhs, op, op_span, rhs);
            }
        })
    }

    fn unary(&mut self) -> PResult<Expr> {
        if !self.at(&T::Minus) {
            return self.power();
        }
        let op_span = self.bump().span;
        // `-9223372036854775808`: the smallest `int`, whose magnitude alone
        // doesn't fit. Only when the minus applies to the literal itself
        // (`-9223372036854775808 ** 2` is `-(9223372036854775808 ** 2)`).
        if self.at(&T::IntMinMagnitude) && !matches!(self.peek_nth(1), T::StarStar) {
            let lit = self.bump().span;
            return Ok(Expr {
                kind: ExprKind::Int(i64::MIN),
                span: op_span.to(lit),
            });
        }
        let operand = self.nested(|p| p.unary())?;
        Ok(Expr {
            span: op_span.to(operand.span),
            kind: ExprKind::Unary {
                op: UnaryOp::Neg,
                op_span,
                operand: Box::new(operand),
            },
        })
    }

    fn power(&mut self) -> PResult<Expr> {
        let base = self.postfix()?;
        if !self.at(&T::StarStar) {
            return Ok(base);
        }
        let op_span = self.bump().span;
        // Right-associative, and the exponent may be negated: `2 ** -1`.
        let exp = self.nested(|p| p.unary())?;
        Ok(Self::binary(base, BinOp::Pow, op_span, exp))
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let mut e = self.atom()?;
        loop {
            match self.peek() {
                T::LParen => {
                    self.bump();
                    let args = self.nested(|p| p.call_args())?;
                    let span = self.since(e.span.start);
                    e = Expr {
                        kind: ExprKind::Call {
                            func: Box::new(e),
                            args,
                        },
                        span,
                    };
                }
                T::Dot => {
                    self.bump();
                    let T::Name(n) = self.peek().clone() else {
                        return Err(self.expected("a field name after `.`"));
                    };
                    let t = self.bump();
                    let span = self.since(e.span.start);
                    e = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(e),
                            name: Ident {
                                name: n,
                                span: t.span,
                            },
                        },
                        span,
                    };
                }
                T::LBracket => {
                    self.bump();
                    let index = self.nested(|p| p.expr())?;
                    self.expect(&T::RBracket, "`]`")?;
                    let span = self.since(e.span.start);
                    e = Expr {
                        kind: ExprKind::Index {
                            base: Box::new(e),
                            index: Box::new(index),
                        },
                        span,
                    };
                }
                _ => return Ok(e),
            }
        }
    }

    /// Arguments after `(`, through the closing `)`.
    fn call_args(&mut self) -> PResult<Vec<Arg>> {
        let mut args: Vec<Arg> = Vec::new();
        let mut reported_order = false;
        while !self.at(&T::RParen) {
            let start = self.span().start;
            let arg = if let (T::Name(n), T::Assign) = (self.peek().clone(), self.peek_nth(1)) {
                let t = self.bump();
                self.bump();
                let value = self.expr()?;
                Arg {
                    name: Some(Ident {
                        name: n,
                        span: t.span,
                    }),
                    span: self.since(start),
                    value,
                }
            } else {
                let value = self.expr()?;
                if !reported_order && args.iter().any(|a| a.name.is_some()) {
                    reported_order = true;
                    self.error_at(
                        value.span,
                        "positional arguments must come before keyword arguments",
                    );
                }
                Arg {
                    name: None,
                    span: value.span,
                    value,
                }
            };
            args.push(arg);
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the argument list"));
            }
        }
        self.bump();
        Ok(args)
    }

    fn atom(&mut self) -> PResult<Expr> {
        let span = self.span();
        let kind = match self.peek().clone() {
            T::Int(v) => ExprKind::Int(v),
            T::IntMinMagnitude => {
                if !self.line_has_lexer_error() {
                    self.diags.push(
                        Diagnostic::error(span, lexer::INT_TOO_LARGE)
                            .with_note(lexer::int_too_large_note()),
                    );
                }
                // From here on the token counts as already reported.
                let here = self.pos.min(self.tokens.len() - 1);
                self.tokens[here].kind = T::Error;
                ExprKind::Error
            }
            T::Float(v) => ExprKind::Float(v),
            T::Str(s) => ExprKind::Str(s),
            T::True => ExprKind::Bool(true),
            T::False => ExprKind::Bool(false),
            T::None => ExprKind::None,
            T::Name(n) => ExprKind::Name(n),
            T::FStr(pieces) => {
                self.bump();
                return Ok(Expr {
                    kind: ExprKind::FStr(self.fstring(&pieces)),
                    span,
                });
            }
            T::LParen => {
                self.bump();
                return self.nested(|p| p.paren_or_tuple(span.start));
            }
            T::LBracket => {
                self.bump();
                return self.nested(|p| p.list_or_comprehension(span.start));
            }
            T::Fn => {
                self.error_at(
                    span,
                    "a lambda can't be an operand here; put it in parentheses: `(fn(x) => ...)`",
                );
                return Err(Recover);
            }
            T::Error if span.is_empty() => return Err(Recover),
            T::Error => ExprKind::Error,
            T::Reserved(w) => {
                self.error_at(span, reserved_message(w));
                return Err(Recover);
            }
            T::LBrace => {
                // Skip the whole literal so nothing cascades after it.
                let mut depth = 0usize;
                loop {
                    match self.peek() {
                        T::LBrace => depth += 1,
                        T::RBrace => depth = depth.saturating_sub(1),
                        T::Eof => break,
                        _ => {}
                    }
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                if !self.line_has_lexer_error() && !self.in_unclosed(span.start) {
                    self.diags.push(
                        Diagnostic::error(span, "Ouro has no dict or set literals")
                            .with_note("use a list of records or tuples"),
                    );
                }
                return Err(Recover);
            }
            _ => return Err(self.expected("an expression")),
        };
        self.bump();
        Ok(Expr { kind, span })
    }

    /// After `(`: a parenthesized expression or a tuple, through the `)`.
    fn paren_or_tuple(&mut self, start: usize) -> PResult<Expr> {
        if self.at(&T::RParen) {
            let _ = self.error_here(
                "an empty tuple `()` isn't supported; a tuple has at least two elements",
            );
            return Err(Recover);
        }
        let first = self.expr()?;
        if !self.at(&T::Comma) {
            self.expect(&T::RParen, "`)`")?;
            return Ok(Expr {
                kind: ExprKind::Paren(Box::new(first)),
                span: self.since(start),
            });
        }
        let mut items = vec![first];
        while self.eat(&T::Comma) {
            if self.at(&T::RParen) {
                break;
            }
            items.push(self.expr()?);
        }
        if items.len() == 1 {
            let _ = self.error_here(
                "a tuple has at least two elements; for a single value, leave out the `,`",
            );
            return Err(Recover);
        }
        if !self.at(&T::RParen) {
            return Err(self.expected("`,` or `)` in the tuple"));
        }
        self.bump();
        Ok(Expr {
            kind: ExprKind::Tuple(items),
            span: self.since(start),
        })
    }

    /// After `[`: a list literal or a comprehension, through the `]`.
    fn list_or_comprehension(&mut self, start: usize) -> PResult<Expr> {
        let mut items = Vec::new();
        while !self.at(&T::RBracket) {
            let item = self.expr()?;
            if items.is_empty() && self.at(&T::For) {
                return self.comprehension(start, item);
            }
            items.push(item);
            if !self.eat(&T::Comma) && !self.at(&T::RBracket) {
                return Err(self.expected("`,` or `]` in the list"));
            }
        }
        self.bump();
        Ok(Expr {
            kind: ExprKind::List(items),
            span: self.since(start),
        })
    }

    /// The clauses of a comprehension after its element, through the `]`.
    /// An iterable or condition is an `or` expression, as in Python, so
    /// `[x for x in xs if p(x)]` doesn't read `xs if ...` as a conditional.
    fn comprehension(&mut self, start: usize, elem: Expr) -> PResult<Expr> {
        let mut clauses = Vec::new();
        loop {
            let clause_start = self.span().start;
            match self.peek().clone() {
                T::For => {
                    self.bump();
                    let target = match self.peek().clone() {
                        T::Name(n) => {
                            let t = self.bump();
                            if matches!(self.peek(), T::Comma) {
                                self.tuple_target_error();
                                return Err(Recover);
                            }
                            if n == "_" {
                                CompTarget::Discard(t.span)
                            } else {
                                CompTarget::Name(Ident {
                                    name: n,
                                    span: t.span,
                                })
                            }
                        }
                        T::LParen => {
                            self.tuple_target_error();
                            return Err(Recover);
                        }
                        _ => return Err(self.expected("a name after `for`")),
                    };
                    self.expect(&T::In, "`in`")?;
                    let iter = self.or_expr()?;
                    clauses.push(CompClause::For {
                        target,
                        span: self.since(clause_start),
                        iter,
                    });
                }
                T::If => {
                    self.bump();
                    let cond = self.or_expr()?;
                    clauses.push(CompClause::If {
                        span: self.since(clause_start),
                        cond,
                    });
                }
                T::RBracket => {
                    self.bump();
                    return Ok(Expr {
                        kind: ExprKind::Comprehension {
                            elem: Box::new(elem),
                            clauses,
                        },
                        span: self.since(start),
                    });
                }
                _ => return Err(self.expected("`for`, `if`, or `]` in the comprehension")),
            }
        }
    }

    /// Parse each embedded expression of an f-string with a sub-lexer that
    /// starts at its offset in the file, so spans point into the f-string.
    fn fstring(&mut self, pieces: &[FStrPiece]) -> Vec<FStrPart> {
        let mut parts = Vec::new();
        for piece in pieces {
            match piece {
                FStrPiece::Lit(value, span) => parts.push(FStrPart::Lit {
                    value: value.clone(),
                    span: *span,
                }),
                FStrPiece::Expr(span, spec) => {
                    let lexed = lexer::lex_fstring_expr(self.src, *span);
                    self.diags.extend(lexed.diagnostics);
                    let mut sub = Parser::new(self.file, self.src, lexed.tokens);
                    sub.embedded = true;
                    sub.depth = self.depth;
                    sub.too_deep = self.too_deep;
                    let expr = match sub.expr() {
                        Ok(e) if sub.at_eof() => e,
                        Ok(_) => {
                            let _ = sub.expected("`}` to end the f-string expression");
                            Expr {
                                kind: ExprKind::Error,
                                span: *span,
                            }
                        }
                        Err(Recover) => Expr {
                            kind: ExprKind::Error,
                            span: *span,
                        },
                    };
                    self.diags.extend(sub.diags);
                    self.too_deep |= sub.too_deep;
                    parts.push(FStrPart::Expr(expr, spec.clone()));
                }
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> Module {
        let out = parse(FileId(0), src);
        assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
        out.module
    }

    fn messages(src: &str) -> Vec<String> {
        parse(FileId(0), src)
            .diagnostics
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    /// A compact s-expression rendering of an expression, for shape tests.
    fn sexpr(e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(v) => v.to_string(),
            ExprKind::Float(v) => format!("{v:?}"),
            ExprKind::Str(s) => format!("{s:?}"),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::None => "None".into(),
            ExprKind::Name(n) => n.clone(),
            ExprKind::FStr(parts) => {
                let ps: Vec<String> = parts
                    .iter()
                    .map(|p| match p {
                        FStrPart::Lit { value, .. } => format!("{value:?}"),
                        FStrPart::Expr(e, _) => sexpr(e),
                    })
                    .collect();
                format!("(f {})", ps.join(" "))
            }
            ExprKind::Call { func, args } => {
                let mut s = format!("(call {}", sexpr(func));
                for a in args {
                    match &a.name {
                        Some(n) => s += &format!(" {}={}", n.name, sexpr(&a.value)),
                        None => s += &format!(" {}", sexpr(&a.value)),
                    }
                }
                s + ")"
            }
            ExprKind::Field { base, name } => format!("(. {} {})", sexpr(base), name.name),
            ExprKind::Index { base, index } => format!("([] {} {})", sexpr(base), sexpr(index)),
            ExprKind::Paren(inner) => format!("(paren {})", sexpr(inner)),
            ExprKind::Unary { op, operand, .. } => {
                let o = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "not",
                };
                format!("({o} {})", sexpr(operand))
            }
            ExprKind::Binary { op, lhs, rhs, .. } => {
                format!("({} {} {})", op.as_str(), sexpr(lhs), sexpr(rhs))
            }
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                format!("(if {} {} {})", sexpr(cond), sexpr(then), sexpr(otherwise))
            }
            ExprKind::List(items) => {
                let items: Vec<String> = items.iter().map(sexpr).collect();
                format!("(list {})", items.join(" "))
            }
            ExprKind::Tuple(items) => {
                let items: Vec<String> = items.iter().map(sexpr).collect();
                format!("(tuple {})", items.join(" "))
            }
            ExprKind::Comprehension { elem, clauses } => {
                let mut s = format!("(comp {}", sexpr(elem));
                for c in clauses {
                    match c {
                        CompClause::For { target, iter, .. } => {
                            let t = match target {
                                CompTarget::Name(n) => n.name.as_str(),
                                CompTarget::Discard(_) => "_",
                            };
                            s += &format!(" (for {t} {})", sexpr(iter));
                        }
                        CompClause::If { cond, .. } => s += &format!(" (if {})", sexpr(cond)),
                    }
                }
                s + ")"
            }
            ExprKind::Lambda(l) => {
                let ps: Vec<&str> = l.params.iter().map(|p| p.name.name.as_str()).collect();
                format!("(fn ({}) {})", ps.join(" "), sexpr(&l.body))
            }
            ExprKind::Error => "<error>".into(),
        }
    }

    fn expr_of(src: &str) -> String {
        let m = parse_ok(&format!("def f() -> None:\n    x = {src}\n"));
        let StmtKind::Let { value, .. } = &m.decls[0].body.as_ref().unwrap().stmts[0].kind else {
            panic!()
        };
        sexpr(value)
    }

    /// The nesting limit counts statements and expressions together, and
    /// catches flat chains as well as recursion. `x = ...` in `main` is two
    /// levels before the expression's own nesting. Runs on a stack as large
    /// as the `ouro` binary's: a debug build's parser frames are big.
    #[test]
    fn nesting_limit() {
        // Runs on the test harness's small default stack: `parse` provides
        // its own.
        let wrap = |e: String| format!("def main() -> None:\n    x = {e}\n");
        let parens = |n: usize| wrap(format!("{}1{}", "(".repeat(n), ")".repeat(n)));
        let chain = |n: usize| wrap(format!("1{}", " + 1".repeat(n)));
        let too_deep = vec!["this is nested too deeply".to_string()];
        assert!(messages(&parens(MAX_NESTING - 2)).is_empty());
        assert_eq!(messages(&parens(MAX_NESTING - 1)), too_deep);
        assert!(messages(&chain(MAX_NESTING - 2)).is_empty());
        assert_eq!(messages(&chain(MAX_NESTING - 1)), too_deep);
        // Far past the limit: one error, and no stack overflow.
        assert_eq!(messages(&parens(100_000)), too_deep);
        assert_eq!(messages(&chain(100_000)), too_deep);
        let mut ifs = String::from("def main() -> None:\n");
        for i in 1..=5000 {
            ifs += &format!("{}if True:\n", " ".repeat(i));
        }
        ifs += &format!("{}pass\n", " ".repeat(5001));
        assert_eq!(messages(&ifs), too_deep);
    }

    #[test]
    fn lambdas() {
        assert_eq!(expr_of("fn(x) => x + 1"), "(fn (x) (+ x 1))");
        assert_eq!(expr_of("fn() => 1"), "(fn () 1)");
        assert_eq!(expr_of("fn(a: int, b) => a"), "(fn (a b) a)");
        // The body extends as far as it can.
        assert_eq!(expr_of("fn(x) => a if c else b"), "(fn (x) (if c a b))");
        assert_eq!(expr_of("fn(x) => fn(y) => x"), "(fn (x) (fn (y) x))");
        assert_eq!(expr_of("f(fn(x) => x, 1)"), "(call f (fn (x) x) 1)");
        assert_eq!(
            expr_of("[fn(x) => x, fn(y) => y]"),
            "(list (fn (x) x) (fn (y) y))"
        );
        assert_eq!(
            expr_of("xs.sorted(key=fn(s) => s.n)"),
            "(call (. xs sorted) key=(fn (s) (. s n)))"
        );
        assert_eq!(expr_of("(fn(x) => x)(1)"), "(call (paren (fn (x) x)) 1)");
        // A return type before `=>`.
        let m = parse_ok("def f() -> None:\n    g = fn(x: int) -> int | None => x\n");
        let StmtKind::Let { value, .. } = &m.decls[0].body.as_ref().unwrap().stmts[0].kind else {
            panic!()
        };
        let ExprKind::Lambda(l) = &value.kind else {
            panic!()
        };
        assert!(matches!(
            l.ret.as_ref().unwrap().kind,
            TypeExprKind::Union(_)
        ));
    }

    #[test]
    fn lambda_mistakes() {
        assert_eq!(
            messages("def f() -> None:\n    g = fn(s) -> s.total\n"),
            vec!["a lambda's body comes after `=>`, not `->`"]
        );
        assert_eq!(
            messages("def f() -> None:\n    g = fn(s) -> g(s)\n    h = 1\n"),
            vec!["a lambda's body comes after `=>`, not `->`"]
        );
        assert_eq!(
            messages("def f() -> None:\n    g = fn(x: int) -> int raises E => x\n"),
            vec!["a lambda's `raises` is inferred from its body"]
        );
        assert_eq!(
            messages("def f() -> None:\n    g = 1 + fn(x) => x\n"),
            vec!["a lambda can't be an operand here; put it in parentheses: `(fn(x) => ...)`"]
        );
        assert!(messages("def f() -> None:\n    g = fn x => x\n")[0].contains("expected `(`"));
    }

    #[test]
    fn function_types() {
        let ret = |src: &str| {
            let m = parse_ok(src);
            m.decls[0].ret.clone().unwrap()
        };
        // The result is a full type: `| None` belongs to it.
        let t = ret("def f() -> fn(int) -> int | None:\n    pass\n");
        let TypeExprKind::Fn {
            params,
            ret: result,
            raises,
        } = &t.kind
        else {
            panic!("{t:?}")
        };
        assert_eq!(params.len(), 1);
        assert!(matches!(result.kind, TypeExprKind::Union(_)));
        assert!(raises.is_none());
        // `raises` belongs to the nearest `fn`.
        let m = parse_ok("def f() -> fn() -> int raises E:\n    pass\n");
        let d = &m.decls[0];
        assert!(d.raises.is_none());
        assert!(matches!(
            &d.ret.as_ref().unwrap().kind,
            TypeExprKind::Fn {
                raises: Some(_),
                ..
            }
        ));
        // Parentheses make it the def's own.
        let m = parse_ok("def f() -> (fn() -> int) raises E:\n    pass\n");
        let d = &m.decls[0];
        assert!(d.raises.is_some());
        assert!(matches!(
            &d.ret.as_ref().unwrap().kind,
            TypeExprKind::Paren(_)
        ));
        // An optional function.
        let t = ret("def f() -> (fn(int) -> int) | None:\n    pass\n");
        let TypeExprKind::Union(parts) = &t.kind else {
            panic!("{t:?}")
        };
        assert!(matches!(parts[0].kind, TypeExprKind::Paren(_)));
        assert!(messages("def f(g: fn(int)) -> None:\n    pass\n")[0]
            .starts_with("expected `->` and a result type after `fn(...)`"));
    }

    #[test]
    fn precedence() {
        assert_eq!(expr_of("1 + 2 * 3 - 4"), "(- (+ 1 (* 2 3)) 4)");
        assert_eq!(expr_of("-2 ** 2"), "(- (** 2 2))");
        assert_eq!(expr_of("2 ** 3 ** 2"), "(** 2 (** 3 2))");
        assert_eq!(expr_of("2 ** -1"), "(** 2 (- 1))");
        assert_eq!(expr_of("a // b % c / d"), "(/ (% (// a b) c) d)");
        assert_eq!(
            expr_of("not a == b and c or d"),
            "(or (and (not (== a b)) c) d)"
        );
        assert_eq!(
            expr_of("a if b or c else d if e else f"),
            "(if (or b c) a (if e d f))"
        );
        assert_eq!(
            expr_of("x is not None and y is None"),
            "(and (is not x None) (is y None))"
        );
        assert_eq!(expr_of("a + b <= c * d"), "(<= (+ a b) (* c d))");
        assert_eq!(expr_of("(a + b) * c"), "(* (paren (+ a b)) c)");
    }

    #[test]
    fn smallest_int_literal() {
        assert_eq!(expr_of("-9223372036854775808"), i64::MIN.to_string());
        assert_eq!(
            expr_of("1 - -9223372036854775808"),
            "(- 1 -9223372036854775808)"
        );
        let too_large = "this integer literal is too large for a 64-bit `int`";
        assert_eq!(
            messages("def f() -> None:\n    x = 9223372036854775808\n"),
            [too_large]
        );
        assert_eq!(
            messages("def f() -> None:\n    x = 1 - 9223372036854775808\n"),
            [too_large]
        );
        // `-a ** b` is `-(a ** b)`: the minus doesn't apply to the literal.
        assert_eq!(
            messages("def f() -> None:\n    x = -9223372036854775808 ** 1\n"),
            [too_large]
        );
    }

    #[test]
    fn postfix_and_calls() {
        assert_eq!(
            expr_of("f(1, x=2)(3).g[0]"),
            "([] (. (call (call f 1 x=2) 3) g) 0)"
        );
        assert_eq!(expr_of("f(\n        1,\n        2,\n    )"), "(call f 1 2)");
        assert_eq!(expr_of("-x.y"), "(- (. x y))");
    }

    #[test]
    fn lists_tuples_and_comprehensions() {
        assert_eq!(expr_of("[]"), "(list )");
        assert_eq!(expr_of("[1, 2,]"), "(list 1 2)");
        assert_eq!(expr_of("(1, \"a\")"), "(tuple 1 \"a\")");
        assert_eq!(expr_of("(1, 2,)"), "(tuple 1 2)");
        assert_eq!(expr_of("(1)"), "(paren 1)");
        assert_eq!(
            expr_of("[f(x, y) for x in xs for y in ys if p(x)]"),
            "(comp (call f x y) (for x xs) (for y ys) (if (call p x)))"
        );
        // The iterable and the condition are `or` expressions.
        assert_eq!(
            expr_of("[a if c else b for _ in xs if c or d]"),
            "(comp (if c a b) (for _ xs) (if (or c d)))"
        );
        assert_eq!(expr_of("xs[0] + [1][0]"), "(+ ([] xs 0) ([] (list 1) 0))");
        let one = |src: &str| {
            let m = messages(&format!("def f() -> None:\n    x = {src}\n"));
            assert_eq!(m.len(), 1, "{src}: {m:?}");
            m[0].clone()
        };
        assert!(one("(1,)").contains("at least two elements"));
        assert!(one("()").contains("empty tuple"));
        assert!(one("[a, b for a in xs]").contains("expected `,` or `]`"));
        assert!(one("[(a, b) for a, b in xs]").contains("binds one name"));
        assert!(one("[a for a xs]").contains("expected `in`"));
    }

    #[test]
    fn literals_and_fstrings() {
        assert_eq!(expr_of("f\"n={n + 1}!\""), "(f \"n=\" (+ n 1) \"!\")");
        assert_eq!(expr_of("True"), "true");
        assert_eq!(expr_of("'s'"), "\"s\"");
        assert_eq!(expr_of("1.5"), "1.5");
    }

    #[test]
    fn fstring_expression_spans_point_into_the_file() {
        let src = "def f() -> None:\n    x = f\"a{ bb + 1 }\"\n";
        let m = parse_ok(src);
        let StmtKind::Let { value, .. } = &m.decls[0].body.as_ref().unwrap().stmts[0].kind else {
            panic!()
        };
        let ExprKind::FStr(parts) = &value.kind else {
            panic!()
        };
        let FStrPart::Expr(e, _) = &parts[1] else {
            panic!()
        };
        let ExprKind::Binary { lhs, .. } = &e.kind else {
            panic!()
        };
        assert_eq!(&src[lhs.span.start..lhs.span.end], "bb");
        assert_eq!(&src[e.span.start..e.span.end], "bb + 1");
    }

    #[test]
    fn fstring_expression_error_column() {
        let src = "def f() -> None:\n    x = f\"a{1 +}\"\n";
        let out = parse(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 1);
        let d = &out.diagnostics[0];
        // Points just after `+`, inside the f-string.
        assert_eq!(d.span.start, src.find("+}").unwrap() + 1);
    }

    #[test]
    fn decl_shape() {
        let m = parse_ok("def add(a: int, b: int | None) -> int:\n    return a\n\ndef main() -> None:\n    pass\n");
        assert_eq!(m.decls.len(), 2);
        let d = &m.decls[0];
        assert_eq!(d.head, DeclHead::Def);
        assert_eq!(d.name.name, "add");
        let params = d.params.as_ref().unwrap();
        assert_eq!(params.len(), 2);
        assert!(
            matches!(&params[1].ty.as_ref().unwrap().kind, TypeExprKind::Union(parts) if parts.len() == 2)
        );
        assert!(
            matches!(&d.ret.as_ref().unwrap().kind, TypeExprKind::Name { name, .. } if name.name == "int")
        );
        assert!(d.type_params.is_empty() && d.relation.is_none() && !d.header_error);
        assert!(matches!(
            m.decls[1].ret.as_ref().unwrap().kind,
            TypeExprKind::None
        ));
    }

    #[test]
    fn statement_shapes() {
        let src = "\
def f(x: int) -> int:
    a = 1
    b: int | None = None
    _ = g()
    g()
    if x > 0:
        return 1
    elif x < 0:
        pass
    else:
        return
    return a
";
        let m = parse_ok(src);
        let stmts = &m.decls[0].body.as_ref().unwrap().stmts;
        assert!(
            matches!(&stmts[0].kind, StmtKind::Let { target: BindTarget::Name(n), ty: None, .. } if n.name == "a")
        );
        assert!(matches!(&stmts[1].kind, StmtKind::Let { ty: Some(_), .. }));
        assert!(matches!(
            &stmts[2].kind,
            StmtKind::Let {
                target: BindTarget::Discard(_),
                ..
            }
        ));
        assert!(matches!(&stmts[3].kind, StmtKind::Expr(_)));
        let StmtKind::If {
            branches,
            else_body,
        } = &stmts[4].kind
        else {
            panic!()
        };
        assert_eq!(branches.len(), 2);
        assert!(matches!(
            else_body.as_ref().unwrap().stmts[0].kind,
            StmtKind::Return(None)
        ));
        assert!(matches!(&stmts[5].kind, StmtKind::Return(Some(_))));
        assert_eq!(
            &src[stmts[4].span.start..stmts[4].span.end]
                .lines()
                .last()
                .unwrap()
                .trim(),
            &"return"
        );
    }

    #[test]
    fn generic_type_syntax() {
        let m = parse_ok("def f(x: list[int | None]) -> dict[str, int]:\n    pass\n");
        let ret = m.decls[0].ret.as_ref().unwrap();
        assert!(matches!(&ret.kind, TypeExprKind::Name { args, .. } if args.len() == 2));
    }

    #[test]
    fn recovery_statement_keeps_rest_of_block() {
        let src = "def f() -> int:\n    x = (1 +\n    y = 2\n    return y\n";
        let out = parse(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
        let stmts = &out.module.decls[0].body.as_ref().unwrap().stmts;
        assert_eq!(stmts.len(), 3);
        // The broken binding still binds `x`, with an error value.
        assert!(matches!(
            &stmts[0].kind,
            StmtKind::Let {
                value: Expr {
                    kind: ExprKind::Error,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(stmts[2].kind, StmtKind::Return(Some(_))));
    }

    #[test]
    fn recovery_two_functions() {
        let src = "def f() -> int:\n    return 1 +\n\ndef g(a int) -> int:\n    return a\n\ndef h() -> None:\n    pass\n";
        let out = parse(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 2, "{:#?}", out.diagnostics);
        let names: Vec<_> = out
            .module
            .decls
            .iter()
            .map(|d| d.name.name.as_str())
            .collect();
        assert_eq!(names, vec!["f", "g", "h"]);
        assert!(out.module.decls[1].header_error);
        assert!(out.module.decls[2].body.is_some());
    }

    #[test]
    fn missing_colon_still_parses_body() {
        let out = parse(FileId(0), "def f() -> int\n    return 1 +\n");
        // One error for the colon, one for the body: both are real mistakes.
        assert_eq!(out.diagnostics.len(), 2, "{:#?}", out.diagnostics);
        assert!(out.module.decls[0].body.is_some());
    }

    #[test]
    fn bad_if_condition_keeps_block() {
        let src = "def f(x: int) -> int:\n    if x < < 1:\n        return 1\n    return 2\n";
        let out = parse(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
        let stmts = &out.module.decls[0].body.as_ref().unwrap().stmts;
        let StmtKind::If { branches, .. } = &stmts[0].kind else {
            panic!()
        };
        assert!(matches!(branches[0].cond.kind, ExprKind::Error));
        assert!(matches!(
            branches[0].body.stmts[0].kind,
            StmtKind::Return(Some(_))
        ));
    }

    #[test]
    fn guiding_errors() {
        let cases = [
            (
                "def f() -> None:\n    while True:\n        pass\n",
                "`while` loops don't exist",
            ),
            (
                "def f() -> None:\n    for x in y:\n        pass\n",
                "`for` loops don't exist",
            ),
            (
                "def f() -> None:\n    x = 1\n    x += 1\n",
                "bindings are immutable; write a new name instead of `x += 1`",
            ),
            (
                "def f() -> None:\n    x = a < b < c\n",
                "comparisons can't be chained",
            ),
            (
                "def f() -> None:\n    x = lambda: 1\n",
                "`lambda` doesn't exist",
            ),
            ("class A:\n    pass\n", "`class` doesn't exist"),
            ("print(1)\n", "expected a declaration"),
            (
                "def f() -> None:\n    if x = 1:\n        pass\n",
                "use `==`",
            ),
            (
                "def f(a) -> None:\n    pass\n",
                "parameter `a` needs a type annotation",
            ),
            ("def f():\n    pass\n", "needs a return type"),
            // A missing return type and `:` is one mistake, not two.
            ("def f()\n    pass\n", "needs a return type"),
            (
                "def f() -> None:\n    g(x=1, 2)\n",
                "positional arguments must come before",
            ),
        ];
        for (src, want) in cases {
            let msgs = messages(src);
            assert_eq!(msgs.len(), 1, "{src}: {msgs:?}");
            assert!(msgs[0].contains(want), "{src}: {msgs:?}");
        }
    }

    #[test]
    fn unexpected_indent_reports_once_and_keeps_statements() {
        let src = "def f() -> int:\n    x = 1\n        y = 2\n        z = 3\n    return x\n";
        let out = parse(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
        assert_eq!(out.module.decls[0].body.as_ref().unwrap().stmts.len(), 4);
    }

    #[test]
    fn unclosed_paren_reports_once() {
        let src = "def f() -> int:\n    x = g(1,\n    return x\n";
        let out = parse(FileId(0), src);
        assert_eq!(out.diagnostics.len(), 1, "{:#?}", out.diagnostics);
        let stmts = &out.module.decls[0].body.as_ref().unwrap().stmts;
        assert_eq!(stmts.len(), 2);
    }

    #[test]
    fn errors_from_lexer_are_not_repeated() {
        for src in [
            "def f() -> None:\n    x = 99999999999999999999\n",
            "def f() -> None:\n    x = 1 $ 2\n",
            "def f() -> None:\n    x = \"abc\n",
            "def f() -> None:\n    x = g(1\n",
        ] {
            let msgs = messages(src);
            assert_eq!(msgs.len(), 1, "{src}: {msgs:?}");
        }
    }

    #[test]
    fn records() {
        let src = "\
record Invoice implements Eq:
    id: str
    note: str | None = None

    property total(self) -> int:
        return 0

    def with_note(self, note: str) -> Invoice:
        return replace(self, note=note)
";
        let m = parse_ok(src);
        let d = &m.decls[0];
        assert_eq!(
            (d.head, d.name.name.as_str()),
            (DeclHead::Record, "Invoice")
        );
        assert!(d.body.is_none() && d.params.is_none());
        let rel = d.relation.as_ref().unwrap();
        assert!(matches!(&rel.target.kind, TypeExprKind::Name { name, .. } if name.name == "Eq"));
        assert_eq!(d.members.len(), 4);
        let Member::Field(note) = &d.members[1] else {
            panic!("a field")
        };
        assert_eq!(note.name.name, "note");
        assert!(matches!(note.ty.kind, TypeExprKind::Union(_)));
        assert!(matches!(
            note.default.as_ref().unwrap().kind,
            ExprKind::None
        ));
        let Member::Decl(total) = &d.members[2] else {
            panic!("a property")
        };
        assert_eq!(total.head, DeclHead::Property);
        let params = total.params.as_ref().unwrap();
        assert_eq!(params.len(), 1);
        assert_eq!(
            (params[0].name.name.as_str(), &params[0].ty),
            ("self", &None)
        );
        let Member::Decl(method) = &d.members[3] else {
            panic!("a method")
        };
        assert_eq!(method.head, DeclHead::Def);
        let params = method.params.as_ref().unwrap();
        assert!(params[0].ty.is_none() && params[1].ty.is_some());
    }

    #[test]
    fn wrapping_records_and_aliases() {
        let m = parse_ok("record InvoiceId(str)\ntype MaybeName = str | None\n");
        assert_eq!(m.decls.len(), 2);
        assert_eq!(m.decls[0].head, DeclHead::Record);
        assert!(m.decls[0].value.is_some() && m.decls[0].members.is_empty());
        assert_eq!(m.decls[1].head, DeclHead::Type);
        assert!(matches!(
            m.decls[1].value.as_ref().unwrap().kind,
            TypeExprKind::Union(_)
        ));
        // The head words are ordinary names elsewhere, and so is `newtype`.
        parse_ok("def f(type: int) -> int:\n    record = type\n    return record\n");
        parse_ok("def f(newtype: int) -> int:\n    return newtype\n");
        // With a body of methods, properties and a relation.
        let src = "\
record Cents(int) implements Eq:
    def dollars(self) -> int:
        return self.value // 100

    property even(self) -> bool:
        return self.value % 2 == 0
";
        let m = parse_ok(src);
        let d = &m.decls[0];
        assert!(d.value.is_some() && d.relation.is_some());
        assert_eq!(d.members.len(), 2);
        assert_eq!(
            messages("record A(int):\n    x: int\n    def f(self) -> int:\n        return 1\n"),
            ["`A` wraps one `int`, so it can't declare fields"]
        );
        assert_eq!(
            messages("record A(int, str)\n"),
            ["a record wraps exactly one value, as in `record InvoiceId(str)`; declare fields in its body, one per line"]
        );
        assert_eq!(
            messages("record A(id: str)\n"),
            ["a record's fields go in its body, one per line, as in `id: str`"]
        );
        assert_eq!(
            messages("newtype InvoiceId = str\nnewtype OrderId = int\n"),
            [
                "`newtype` isn't a declaration in Ouro",
                "`newtype` isn't a declaration in Ouro"
            ]
        );
    }

    #[test]
    fn self_needs_a_type_outside_records() {
        assert_eq!(
            messages("def f(self) -> int:\n    return 1\n"),
            ["parameter `self` needs a type annotation, as in `self: int`"]
        );
    }

    #[test]
    fn record_errors_recover_per_member() {
        let src = "\
record Empty:

record Good:
    a = 1
    b: int
    pass
    def broken(self) int:
        return 1
    c: str

property p(self) -> int:
    return 1

type Bad str
";
        let out = parse(FileId(0), src);
        let msgs: Vec<_> = out.diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            msgs,
            [
                "expected an indented record body with at least one field",
                "a field needs a type, as in `a: int = ...`",
                "expected a field (`name: type`), a method (`def`) or a `property` in the record body",
                "this method needs a return type after its parameters, as in `-> None`",
                "a `property` belongs inside a `record`",
                "expected `=` after the type name, as in `type Name = str`, found `str`",
            ]
        );
        let good = &out.module.decls[1];
        let names: Vec<_> = good
            .members
            .iter()
            .map(|m| match m {
                Member::Field(f) => f.name.name.as_str(),
                Member::Decl(d) => d.name.name.as_str(),
                Member::Const(c) => c.name.name.as_str(),
            })
            .collect();
        assert_eq!(names, ["b", "broken", "c"]);
    }

    #[test]
    fn contracts_modules_and_postings() {
        let src = "contract C[T]:\n    id: str\n    def req(x: T) -> str\n    def dflt(x: T) -> str:\n        return Self.req(x)\n\nmodule M implements C[int]:\n    id = \"m\"\n\n    def req(x: int) -> str:\n        return \"\"\n\nposting P(int):\n    id = \"p\"\n\n    def req(x):\n        return \"\"\n";
        let m = parse_ok(src);
        assert_eq!(m.decls.len(), 3);
        let c = &m.decls[0];
        assert_eq!(c.head, DeclHead::Contract);
        assert_eq!(c.type_params.len(), 1);
        let bodies: Vec<bool> = c
            .members
            .iter()
            .filter_map(|m| match m {
                Member::Decl(d) => Some(d.body.is_some()),
                _ => None,
            })
            .collect();
        assert_eq!(bodies, [false, true]);
        let imp = &m.decls[1];
        assert_eq!(imp.head, DeclHead::Module);
        assert!(imp.relation.is_some());
        assert!(matches!(imp.members[0], Member::Const(_)));
        let p = &m.decls[2];
        assert_eq!(p.head, DeclHead::Posting);
        assert!(p.value.is_some());
        let Member::Decl(hook) = &p.members[1] else {
            panic!("a hook")
        };
        assert!(hook.params.as_ref().unwrap()[0].ty.is_none());
        assert!(hook.ret.is_none());
    }

    #[test]
    fn hook_errors() {
        // Annotations are required outside a posting.
        assert!(
            !messages("module M implements C[int]:\n    def f(x):\n        return 1\n").is_empty()
        );
        // A hook without a body is only for contracts.
        assert!(!messages("module M implements C[int]:\n    def f(x: int) -> int\n").is_empty());
        assert!(!messages("module M:\n    id = \"x\"\n").is_empty());
    }

    #[test]
    fn assigning_a_field_suggests_replace() {
        let out = parse(FileId(0), "def f(inv: R) -> None:\n    inv.total = 120\n");
        assert_eq!(
            out.diagnostics[0].message,
            "records are immutable, so a field can't be reassigned"
        );
        assert_eq!(
            out.diagnostics[0].notes,
            ["make an updated copy with `replace(inv, total=120)`"]
        );
    }

    /// A compact rendering of a pattern, for shape tests.
    fn pat(p: &Pattern) -> String {
        match &p.kind {
            PatternKind::Wildcard => "_".into(),
            PatternKind::Binding(i) => format!("bind:{}", i.name),
            PatternKind::Literal(Literal::Int(v)) => v.to_string(),
            PatternKind::Literal(Literal::Str(v)) => format!("{v:?}"),
            PatternKind::Literal(Literal::Bool(v)) => v.to_string(),
            PatternKind::Literal(Literal::Float(v)) => v.to_string(),
            PatternKind::None => "None".into(),
            PatternKind::Ctor {
                name, args: None, ..
            } => name.name.clone(),
            PatternKind::Ctor {
                name,
                args: Some(args),
                ..
            } => {
                let args: Vec<String> = args
                    .iter()
                    .map(|a| match &a.name {
                        Some(n) => format!("{}={}", n.name, pat(&a.pat)),
                        None => pat(&a.pat),
                    })
                    .collect();
                format!("{}({})", name.name, args.join(", "))
            }
            PatternKind::Or(alts) => {
                let alts: Vec<String> = alts.iter().map(pat).collect();
                format!("(or {})", alts.join(" "))
            }
            PatternKind::As { pat: p, name } => format!("(as {} {})", pat(p), name.name),
            PatternKind::Paren(p) => format!("[{}]", pat(p)),
            PatternKind::Tuple(items) => {
                let items: Vec<String> = items.iter().map(pat).collect();
                format!("(tuple {})", items.join(" "))
            }
            PatternKind::List { items, rest } => {
                let mut parts: Vec<String> = items.iter().map(pat).collect();
                if let Some(r) = rest {
                    parts.push(format!("*{}", r.name.as_ref().map_or("_", |n| &n.name)));
                }
                format!("list[{}]", parts.join(" "))
            }
            PatternKind::Error => "<error>".into(),
        }
    }

    fn arms_of(src: &str) -> Vec<(String, bool)> {
        let m = parse_ok(src);
        let body = m.decls[0].body.as_ref().unwrap();
        let StmtKind::Match { arms, .. } = &body.stmts[0].kind else {
            panic!("not a match");
        };
        arms.iter()
            .map(|a| (pat(&a.pattern), a.guard.is_some()))
            .collect()
    }

    #[test]
    fn enums() {
        let m = parse_ok(
            "enum Shape implements Eq:\n    Circle(radius: int)\n    Rect(width: int, height: int,)\n    Empty\n",
        );
        let d = &m.decls[0];
        assert_eq!(d.head, DeclHead::Enum);
        assert_eq!(d.name.name, "Shape");
        assert!(d.relation.is_some());
        let names: Vec<(&str, usize, bool)> = d
            .variants
            .iter()
            .map(|v| (v.name.name.as_str(), v.fields.len(), v.parens))
            .collect();
        assert_eq!(
            names,
            [("Circle", 1, true), ("Rect", 2, true), ("Empty", 0, false)]
        );
        assert!(messages("enum E[T]:\n    A\n").is_empty());
        assert_eq!(
            messages("enum E(str):\n    A = \"a\"\n"),
            ["enums with values aren't supported yet"]
        );
        assert_eq!(
            messages("enum E:\n    A(x)\n    B\n"),
            ["expected `:` and a type after the field name, as in `x: int`, found `)`"]
        );
        // `enum` is still an ordinary name elsewhere.
        parse_ok("def f(enum: int) -> int:\n    return enum\n");
    }

    #[test]
    fn match_statements_and_patterns() {
        let src = "\
def f(x: int) -> int:
    match x:
        case 0 | 1:
            return 1
        case -5:
            return 2
        case Circle(r, w=_) as c:
            return 3
        case Rect(width=Point(x=0, y=y), label=\"a\") if y > 1:
            return 4
        case (None | True) as b:
            return 5
        case other:
            return 6
        case (a, [b, *rest]):
            return 7
        case [*_]:
            return 8
";
        assert_eq!(
            arms_of(src),
            [
                ("(or 0 1)".to_string(), false),
                ("-5".to_string(), false),
                ("(as Circle(bind:r, w=_) c)".to_string(), false),
                (
                    "Rect(width=Point(x=0, y=bind:y), label=\"a\")".to_string(),
                    true
                ),
                ("(as [(or None true)] b)".to_string(), false),
                ("bind:other".to_string(), false),
                ("(tuple bind:a list[bind:b *rest])".to_string(), false),
                ("list[*_]".to_string(), false),
            ]
        );
    }

    #[test]
    fn match_and_case_are_ordinary_names() {
        parse_ok("def f(match: int, case: int) -> int:\n    x = match + case\n    match = x\n    return match\n");
    }

    #[test]
    fn match_errors() {
        assert_eq!(
            messages("def f(x: int) -> int:\n    match x\n        case 1:\n            return 1\n"),
            ["expected `:` after the `match` subject"]
        );
        assert_eq!(
            messages("def f(x: int) -> int:\n    match x:\n        return 1\n"),
            ["expected `case` here: a `match` contains only `case` arms"]
        );
        assert_eq!(
            messages("def f(x: int) -> int:\n    match x:\n        case Shape.Circle(r):\n            return r\n"),
            ["patterns name cases without the enum: write `Circle`"]
        );
        assert_eq!(
            messages(
                "def f(x: int) -> int:\n    match x:\n        case [*a, 1]:\n            return 1\n"
            ),
            ["the `*` item must come last in a list pattern"]
        );
        assert_eq!(
            messages(
                "def f(x: int) -> int:\n    match x:\n        case ():\n            return 1\n"
            ),
            ["tuple patterns need at least one element"]
        );
        assert_eq!(
            messages("def f(x: int) -> int:\n    match x:\n        case Foo(a=1, 2):\n            return 1\n"),
            ["positional patterns must come before named ones"]
        );
        // The arm after a broken one is still parsed.
        let out = parse(
            FileId(0),
            "def f(x: int) -> int:\n    match x:\n        case 1 |:\n            return 1\n        case _:\n            return 2\n",
        );
        assert_eq!(out.diagnostics.len(), 1);
        let body = out.module.decls[0].body.as_ref().unwrap();
        let StmtKind::Match { arms, .. } = &body.stmts[0].kind else {
            panic!("not a match");
        };
        assert_eq!(arms.len(), 2);
    }

    #[test]
    fn type_parameters() {
        let m = parse_ok("def f[T, U: Eq](x: T, y: U) -> T:\n    return x\n");
        let d = &m.decls[0];
        let names: Vec<&str> = d.type_params.iter().map(|p| p.name.name.as_str()).collect();
        assert_eq!(names, ["T", "U"]);
        assert!(d.type_params[0].bound.is_none() && d.type_params[1].bound.is_some());
        let m = parse_ok("record Page[T]:\n    items: list[T]\n");
        assert_eq!(m.decls[0].type_params.len(), 1);
        let m = parse_ok("enum Result2[T, E]:\n    Ok2(value: T)\n    Err2(error: E)\n");
        assert_eq!(m.decls[0].type_params.len(), 2);
        let m = parse_ok("def f[T,](x: T) -> T:\n    return x\n");
        assert_eq!(m.decls[0].type_params.len(), 1);
        assert_eq!(
            messages("def f[](x: int) -> int:\n    return x\n"),
            ["expected a type parameter name, as in `[T]`, found `]`"]
        );
        assert_eq!(
            messages("record R:\n    x: int\n    def m[T](self, y: T) -> T:\n        return y\n"),
            ["generic methods aren't supported yet"]
        );
        assert_eq!(
            messages("type N[T] = int\n"),
            ["generic type declarations aren't supported yet"]
        );
        assert_eq!(
            messages("record N[T](int)\n"),
            ["a generic record can't wrap a value yet"]
        );
    }

    #[test]
    fn except_clauses() {
        let src = "def f(x: int | None) -> int:\n    a = g(x) except:\n        return 0\n    b = g(x) except err:\n        return 1\n    c = g(x) except: return 2\n    return a + b + c\n";
        let m = parse_ok(src);
        let stmts = &m.decls[0].body.as_ref().unwrap().stmts;
        let ex = |i: usize| match &stmts[i].kind {
            StmtKind::Let { except, .. } => except.clone().expect("an except clause"),
            _ => panic!("not a binding"),
        };
        assert!(ex(0).binding.is_none());
        assert_eq!(ex(1).binding.as_ref().unwrap().name, "err");
        assert_eq!(ex(2).block.stmts.len(), 1);
        assert!(matches!(
            ex(2).block.stmts[0].kind,
            StmtKind::Return(Some(_))
        ));
        // A `try` is still an error, but `except` after a value is a clause.
        assert_eq!(
            messages("def f() -> int:\n    x = g() except\n    return x\n"),
            ["expected `:` after `except`, found the end of the line"]
        );
    }

    #[test]
    fn raises_raise_and_try() {
        let src = "def f(x: int) -> int | None raises A | B:\n    try:\n        raise A(1)\n    except A(v) if v > 0: return 1\n    except:\n        raise\n    return None\n";
        let m = parse_ok(src);
        let d = &m.decls[0];
        let r = d.raises.as_ref().expect("a raises clause");
        assert_eq!(r.types.len(), 2);
        assert!(matches!(
            d.ret.as_ref().unwrap().kind,
            TypeExprKind::Union(_)
        ));
        let stmts = &d.body.as_ref().unwrap().stmts;
        let StmtKind::Try { body, arms, .. } = &stmts[0].kind else {
            panic!("not a try");
        };
        assert!(matches!(body.stmts[0].kind, StmtKind::Raise(Some(_))));
        assert_eq!(arms.len(), 2);
        assert!(arms[0].guard.is_some() && arms[0].pattern.is_some());
        assert!(arms[1].pattern.is_none());
        assert!(matches!(arms[1].body.stmts[0].kind, StmtKind::Raise(None)));
        assert_eq!(
            messages("def f() -> int:\n    try:\n        pass\n    return 1\n"),
            ["`try` needs at least one `except` clause"]
        );
    }
}
