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

use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::*;
use crate::pipeline::lexer::{self, Comment, Token, TokenKind as T};
pub(crate) use draft::DeclDraft;
pub(crate) use ouro_rt::syntax::{view as v, Kind, Node, View};

pub struct ParseOutput {
    pub module: Module,
    /// The module's declarations as the parser builds them; `module.decls`
    /// is lifted from these.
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
    let module = Module {
        imports,
        decls: tree.iter().map(crate::pipeline::ast::lift::decl).collect(),
        span: p.sp(0, src.len()),
    };
    let mut diagnostics = lexed.diagnostics;
    diagnostics.extend(p.diags);
    if !p.too_deep {
        diagnostics.extend(check_nesting(src, &module));
    }
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    ParseOutput {
        module,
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
fn check_nesting(src: &str, module: &Module) -> Vec<Diagnostic> {
    enum Item<'a> {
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
        let mut stack: Vec<(Item, usize, Span)> = body
            .stmts
            .iter()
            .map(|s| (Item::Stmt(s), 1, s.span))
            .collect();
        while let Some((node, depth, stmt)) = stack.pop() {
            if depth > MAX_NESTING {
                diags.push(too_deep_diagnostic(first_line(src, stmt)));
                break;
            }
            let d = depth + 1;
            match node {
                Item::Stmt(s) => match &s.kind {
                    StmtKind::Let { value: e, .. }
                    | StmtKind::Return(Some(e))
                    | StmtKind::Raise(Some(e))
                    | StmtKind::Expr(e) => stack.push((Item::Expr(e), d, s.span)),
                    StmtKind::Yield { value: e, .. } => stack.push((Item::Expr(e), d, s.span)),
                    StmtKind::With { call, body, .. } => {
                        stack.push((Item::Expr(call), d, s.span));
                        stack.extend(body.stmts.iter().map(|s| (Item::Stmt(s), d, s.span)));
                    }
                    StmtKind::Try { body, arms, .. } => {
                        stack.extend(body.stmts.iter().map(|s| (Item::Stmt(s), d, s.span)));
                        for arm in arms {
                            if let Some(g) = &arm.guard {
                                stack.push((Item::Expr(g), d, s.span));
                            }
                            stack.extend(arm.body.stmts.iter().map(|s| (Item::Stmt(s), d, s.span)));
                        }
                    }
                    StmtKind::If {
                        branches,
                        else_body,
                    } => {
                        let blocks = branches.iter().map(|b| &b.body).chain(else_body);
                        for b in branches {
                            stack.push((Item::Expr(&b.cond), d, s.span));
                        }
                        for b in blocks {
                            stack.extend(b.stmts.iter().map(|s| (Item::Stmt(s), d, s.span)));
                        }
                    }
                    StmtKind::Match { scrutinee, arms } => {
                        stack.push((Item::Expr(scrutinee), d, s.span));
                        for arm in arms {
                            if let Some(g) = &arm.guard {
                                stack.push((Item::Expr(g), d, s.span));
                            }
                            stack.extend(arm.body.stmts.iter().map(|s| (Item::Stmt(s), d, s.span)));
                        }
                    }
                    StmtKind::Return(None)
                    | StmtKind::Raise(None)
                    | StmtKind::Pass
                    | StmtKind::Error => {}
                },
                Item::Expr(e) => {
                    let kids: Vec<&Expr> = match &e.kind {
                        ExprKind::Paren(x)
                        | ExprKind::Spread(x)
                        | ExprKind::Unary { operand: x, .. }
                        | ExprKind::Field { base: x, .. } => vec![x],
                        ExprKind::Binary { lhs, rhs, .. }
                        | ExprKind::Index {
                            base: lhs,
                            index: rhs,
                        } => vec![lhs, rhs],
                        ExprKind::Slice { base, lo, hi } => std::iter::once(&**base)
                            .chain(lo.iter().map(|x| &**x))
                            .chain(hi.iter().map(|x| &**x))
                            .collect(),
                        ExprKind::Cond {
                            then,
                            cond,
                            otherwise,
                        } => vec![then, cond, otherwise],
                        ExprKind::Call { func, args } => std::iter::once(&**func)
                            .chain(args.iter().map(|a| &a.value))
                            .collect(),
                        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Dict(items) => {
                            items.iter().collect()
                        }
                        ExprKind::Lambda(l) => vec![&l.body],
                        ExprKind::Quote(q) => q.holes.iter().map(|h| &h.expr).collect(),
                        ExprKind::Hole(_) => Vec::new(),
                        ExprKind::Comprehension { elem, clauses }
                        | ExprKind::DictComp { elem, clauses } => std::iter::once(&**elem)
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
                    stack.extend(kids.into_iter().map(|x| (Item::Expr(x), d, stmt)));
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
