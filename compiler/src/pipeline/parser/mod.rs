//! A hand-written, resilient recursive-descent parser with precedence
//! climbing for expressions.
//!
//! The parser never stops at the first error. Recovery points:
//! - a statement that fails records one error and skips to the next line at
//!   the same or a lower indentation (its nested block, if any, is skipped
//!   with it) and becomes a `StmtError` node;
//! - a broken declaration header skips to the next top-level declaration.
//!
//! Internally, parse functions return `Err(Recover)` after reporting a
//! diagnostic; the nearest recovery point catches it. Tokens of kind
//! [`TokenKind::Error`] were already reported by the lexer, so every
//! "expected ..." error that would land on one is suppressed. Together these
//! keep one mistake to one diagnostic.

use crate::constructs::imports::Import;
use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::lexer::{self, Comment, Token, TokenKind as T};
pub(crate) use draft::DeclDraft;
pub(crate) use ouro_rt::syntax::{view as v, Kind, Node, View};

pub struct ParseOutput {
    /// `import` and `from ... import` lines, in source order.
    pub imports: Vec<Import>,
    /// The file's declarations.
    pub tree: Vec<Node>,
    pub comments: Vec<Comment>,
    /// Lexer and parser diagnostics, sorted by position.
    pub diagnostics: Vec<Diagnostic>,
}

/// Lex and parse one file.
pub fn parse(file: FileId, src: &str) -> ParseOutput {
    crate::driver::stack::with_large_stack(|| parse_here(file, src))
}

fn parse_here(file: FileId, src: &str) -> ParseOutput {
    let lexed = lexer::lex(file, src);
    let mut p = Parser::new(file, src, lexed.tokens);
    p.unclosed = lexed.unclosed;
    let (imports, tree) = p.module();
    let mut diagnostics = lexed.diagnostics;
    diagnostics.extend(p.diags);
    if !p.too_deep {
        diagnostics.extend(check_nesting(src, &tree));
    }
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    ParseOutput {
        imports,
        tree,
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
fn check_nesting(src: &str, tree: &[Node]) -> Vec<Diagnostic> {
    use crate::pipeline::tree::subexprs;
    enum Item<'a> {
        Stmt(v::Stmt<'a>),
        Expr(v::Expr<'a>),
    }
    fn block<'a>(stack: &mut Vec<(Item<'a>, usize, Span)>, b: v::Block<'a>, depth: usize) {
        stack.extend(b.stmts().map(|s| (Item::Stmt(s), depth, s.span())));
    }
    let mut diags = Vec::new();
    let tops = tree
        .iter()
        .filter(|d| d.kind != Kind::Hole)
        .map(v::DeclParts);
    let members = tops.clone().flat_map(|d| {
        d.members().items().filter_map(|m| match m {
            v::Member::Decl(d) => Some(d.parts()),
            _ => None,
        })
    });
    for decl in tops.chain(members) {
        let Some(body) = decl.body() else { continue };
        // (node, its depth, the innermost statement around it)
        let mut stack: Vec<(Item, usize, Span)> = Vec::new();
        block(&mut stack, body, 1);
        while let Some((node, depth, stmt)) = stack.pop() {
            if depth > MAX_NESTING {
                diags.push(too_deep_diagnostic(first_line(src, stmt)));
                break;
            }
            let d = depth + 1;
            match node {
                Item::Stmt(s) => {
                    let at = s.span();
                    match s {
                        v::Stmt::Let(l) => stack.push((Item::Expr(l.value()), d, at)),
                        v::Stmt::Return(r) => {
                            stack.extend(r.value().map(|e| (Item::Expr(e), d, at)))
                        }
                        v::Stmt::Raise(r) => {
                            stack.extend(r.value().map(|e| (Item::Expr(e), d, at)))
                        }
                        v::Stmt::ExprStmt(e) => stack.push((Item::Expr(e.expr()), d, at)),
                        v::Stmt::Yield(y) => stack.push((Item::Expr(y.value()), d, at)),
                        v::Stmt::With(w) => {
                            stack.push((Item::Expr(w.call()), d, at));
                            block(&mut stack, w.body(), d);
                        }
                        v::Stmt::Try(t) => {
                            block(&mut stack, t.body(), d);
                            for arm in t.arms() {
                                if let Some(g) = arm.guard() {
                                    stack.push((Item::Expr(g), d, at));
                                }
                                block(&mut stack, arm.body(), d);
                            }
                        }
                        v::Stmt::If(i) => {
                            for b in i.branches() {
                                stack.push((Item::Expr(b.cond()), d, at));
                            }
                            for b in i.branches().map(|b| b.body()).chain(i.else_body()) {
                                block(&mut stack, b, d);
                            }
                        }
                        v::Stmt::Match(m) => {
                            stack.push((Item::Expr(m.scrutinee()), d, at));
                            for arm in m.arms() {
                                let v::Arm::Case(arm) = arm else { continue };
                                if let Some(g) = arm.guard() {
                                    stack.push((Item::Expr(g), d, at));
                                }
                                block(&mut stack, arm.body(), d);
                            }
                        }
                        v::Stmt::Pass(_) | v::Stmt::StmtError(_) => {}
                    }
                }
                Item::Expr(e) => {
                    stack.extend(subexprs(e).into_iter().map(|x| (Item::Expr(x), d, stmt)))
                }
            }
        }
    }
    diags
}

/// Marker: a diagnostic has been reported; unwind to a recovery point.
pub(crate) struct Recover;

pub(crate) type PResult<T> = Result<T, Recover>;

/// What kind of body a hook (`def` without `self`) is being parsed in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HookCtx {
    /// Not in a hook-bearing body: ordinary record methods and functions.
    None,
    /// `contract`: a hook may have no body.
    Contract,
    /// `module ... implements`: ordinary annotated hooks.
    Impl,
    /// `Type implements C:` outside a declaration: its hooks are methods.
    Ext,
    /// `posting`: parameter and return annotations may be left out.
    Posting,
}

/// Top-level head words other than `def`. They are not reserved: they start
/// a declaration only at the start of a top-level line, followed by a name.
pub(super) const TYPE_HEADS: &[&str] = &["record", "type", "enum", "contract", "module", "posting"];

pub(crate) struct Parser<'a> {
    pub(crate) file: FileId,
    pub(crate) src: &'a str,
    pub(crate) tokens: Vec<Token>,
    pub(crate) pos: usize,
    /// End of the last consumed token that is not a layout token.
    pub(crate) prev_end: usize,
    pub(crate) diags: Vec<Diagnostic>,
    /// The last `colon_or_missing` found no `:` and went on anyway.
    pub(crate) colon_was_missing: bool,
    /// See `LexOutput::unclosed`.
    unclosed: Vec<(usize, usize)>,
    /// Parsing an f-string's embedded expression.
    pub(crate) embedded: bool,
    /// How many nested constructs are being parsed right now (see
    /// [`MAX_NESTING`]).
    pub(crate) depth: usize,
    /// "nested too deeply" has been reported.
    pub(crate) too_deep: bool,
    /// The kind of hook body being parsed.
    pub(crate) hooks: HookCtx,
    /// The holes of each `quote:` being parsed, innermost last.
    pub(crate) quotes: Vec<Vec<Node>>,
    /// A `quote:` block just ended the line its statement started on.
    pub(crate) line_ended: bool,
    /// In a header that ends with `:`, where `quote:` is a name and a colon.
    pub(crate) in_header: bool,
    /// The `extern` before the `def` being parsed.
    pub(crate) extern_kw: Option<Span>,
}

pub(crate) fn reserved_message(word: &str) -> String {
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
        "finally" => "`finally` doesn't exist in Ouro; write the cleanup after the `yield` of a `-> T lends` function and call it with `with`".into(),
        "del" => "`del` doesn't exist in Ouro; bindings are immutable".into(),
        "assert" => "`assert` doesn't exist in Ouro".into(),
        "async" | "await" => format!("`{word}` isn't supported yet"),
        "import" | "from" => format!("`{word}` must start a line: `import x` or `from x import a`"),
        _ => format!("`{word}` is a reserved word and can't be used here"),
    }
}

impl<'a> Parser<'a> {
    pub(crate) fn new(file: FileId, src: &'a str, tokens: Vec<Token>) -> Parser<'a> {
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
            quotes: Vec::new(),
            line_ended: false,
            in_header: false,
            extern_kw: None,
        }
    }

    /// Go one nesting level deeper, or report that the code is nested too
    /// deeply (at the current token).
    pub(crate) fn deeper(&mut self) -> PResult<()> {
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
    pub(crate) fn nested<R>(&mut self, f: impl FnOnce(&mut Self) -> PResult<R>) -> PResult<R> {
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
    pub(crate) fn chain(&mut self, f: impl FnOnce(&mut Self) -> PResult<Node>) -> PResult<Node> {
        let depth = self.depth;
        let r = f(self);
        self.depth = depth;
        r
    }
}

mod decls;
pub(crate) mod draft;
mod exprs;
mod recover;
mod stmts;
mod tokens;
mod types;

#[cfg(test)]
pub(crate) mod tests;
