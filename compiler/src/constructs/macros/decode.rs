//! What a macro returned: [`Node`] → AST.

use ouro_rt::syntax::Kind;
use std::collections::{HashMap, HashSet};

use ouro_rt::macros::Node;

use super::encode::{hash, slot, Ast, Saved};
use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::*;

/// Where a node a macro made came from.
#[derive(Clone, Debug)]
pub struct Expansion {
    pub macro_name: String,
    /// For a node at the use: the macro code that made it.
    pub code: Option<Span>,
    /// For a node in the macro's own code (its `quote:`): the use.
    pub at_use: Option<Span>,
    /// The operator of an `and` or `or` the macro replaced.
    pub op_span: Option<Span>,
    /// Copied from the default hook of this contract, not made by a macro.
    pub contract: bool,
}

pub(crate) struct Dec<'a> {
    pub spans: &'a [Span],
    pub saved: &'a [Option<Saved>],
    pub used: HashSet<usize>,
    pub use_span: Span,
    pub next_mark: &'a mut u32,
    pub expansions: &'a mut HashMap<Span, Expansion>,
    pub expansion: Expansion,
    /// The macro's file and its text; `None` for the built-in macros, whose
    /// code stands at the use.
    pub macro_src: Option<(FileId, &'a str)>,
    pub diags: Vec<Diagnostic>,
}

type R<T> = Result<T, ()>;

impl Dec<'_> {
    fn fresh(&mut self, span: Span) -> Span {
        *self.next_mark += 1;
        span.marked(*self.next_mark)
    }

    pub(crate) fn span(&mut self, at: i64) -> Span {
        if at == ouro_rt::macros::USER {
            let s = self.fresh(self.use_span);
            let mut origin = self.expansion.clone();
            origin.at_use = Some(self.use_span);
            self.expansions.insert(s, origin);
            return s;
        }
        if at >= 0 && (at as usize) < self.spans.len() {
            let s = self.spans[at as usize];
            if self.used.insert(at as usize) {
                return s;
            }
            let copy = self.fresh(s);
            if let Some(x) = self.expansions.get(&s).cloned() {
                self.expansions.insert(copy, x);
            }
            return copy;
        }
        let mut origin = self.expansion.clone();
        let s = match self.macro_src {
            Some((file, text)) if at < 0 => {
                let start = ((-at - 1) as usize).min(text.len());
                let word = text[start..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(text.len() - start);
                origin.at_use = Some(self.use_span);
                self.fresh(Span::new(
                    file,
                    start,
                    start + word.max(1).min(text.len() - start),
                ))
            }
            _ => self.fresh(self.use_span),
        };
        self.expansions.insert(s, origin);
        s
    }

    /// The AST a node the macro handed back unchanged came from.
    fn restore(&mut self, n: &Node) -> Option<Ast> {
        if n.at < 0 {
            return None;
        }
        let at = n.at as usize;
        let saved = self.saved.get(at)?.as_ref()?;
        if saved.hash != hash(n) || (at..at + saved.size).any(|i| self.used.contains(&i)) {
            return None;
        }
        self.used.extend(at..at + saved.size);
        Some(saved.ast.clone())
    }

    fn bad(&mut self, n: &Node, expected: &str) {
        let span = self.span(n.at);
        let found = n.kind.name();
        self.diags.push(Diagnostic::error(
            span,
            format!(
                "macro `{}` made a `{found}` node where {expected} goes",
                self.expansion.macro_name
            ),
        ));
    }

    /// An `error` node: report it where it points.
    pub(crate) fn error_node(&mut self, n: &Node) {
        let at = n.children.first().map_or(n.at, |c| c.at);
        let span = if at == -1 {
            self.use_span
        } else {
            self.span(at)
        };
        self.diags.push(Diagnostic::error(span, n.text.clone()));
    }

    fn ident(&mut self, text: &str, at: i64) -> Ident {
        Ident {
            name: text.to_string(),
            span: self.span(at),
        }
    }

    fn kid<'n>(&mut self, n: &'n Node, i: usize, expected: &str) -> R<&'n Node> {
        match n.children.get(i) {
            Some(c) => Ok(c),
            None => {
                self.bad(n, expected);
                Err(())
            }
        }
    }

    fn opt<T>(&mut self, n: &Node, f: impl FnOnce(&mut Self, &Node) -> R<T>) -> R<Option<T>> {
        if n.kind == Kind::Absent {
            return Ok(None);
        }
        f(self, n).map(Some)
    }

    fn flag(&mut self, n: &Node) -> Option<Span> {
        (n.kind != Kind::Absent).then(|| self.span(n.at))
    }

    // ----- expressions ---------------------------------------------------------

    pub(crate) fn expr(&mut self, n: &Node) -> Expr {
        if let Some(Ast::Expr(e)) = self.restore(n) {
            return e;
        }
        let span = self.span(n.at);
        let kind = self.expr_kind(n).unwrap_or(ExprKind::Error);
        Expr { kind, span }
    }

    fn exprs(&mut self, ns: &[Node]) -> Vec<Expr> {
        ns.iter().map(|c| self.expr(c)).collect()
    }

    fn expr_kind(&mut self, n: &Node) -> R<ExprKind> {
        let c = &n.children;
        Ok(match n.kind {
            Kind::Int => match n.text.parse() {
                Ok(v) => ExprKind::Int(v),
                Err(_) => return self.malformed(n, "an `int`"),
            },
            Kind::Float => match n.text.parse() {
                Ok(v) => ExprKind::Float(v),
                Err(_) => return self.malformed(n, "a `float`"),
            },
            Kind::Str => ExprKind::Str(n.text.clone()),
            Kind::Bool => ExprKind::Bool(n.text == "True"),
            Kind::NoneLit => ExprKind::None,
            Kind::Name => ExprKind::Name(n.text.clone()),
            Kind::Fstr => {
                let mut parts = Vec::new();
                for p in c {
                    match p.kind {
                        Kind::FstrLit => parts.push(FStrPart::Lit {
                            value: p.text.clone(),
                            span: self.span(p.at),
                        }),
                        Kind::FstrExpr => {
                            let x = self.kid(p, 0, "an f-string part")?;
                            let x = self.expr(x);
                            let spec = match p.children.get(1) {
                                Some(s) if s.kind == Kind::Spec => self.spec(s),
                                _ => None,
                            };
                            parts.push(FStrPart::Expr(x, spec));
                        }
                        _ => {
                            self.bad(p, "an f-string part");
                            return Err(());
                        }
                    }
                }
                ExprKind::FStr(parts)
            }
            Kind::Call => {
                let func = self.kid(n, 0, "a function")?;
                let func = Box::new(self.expr(func));
                let mut args = Vec::new();
                for a in &c[1..] {
                    if a.kind != Kind::Arg {
                        self.bad(a, "an argument");
                        return Err(());
                    }
                    let v = self.kid(a, 0, "an argument's value")?;
                    let span = self.span(a.at);
                    let name = (!a.text.is_empty()).then(|| Ident {
                        name: a.text.clone(),
                        span,
                    });
                    args.push(Arg {
                        name,
                        value: self.expr(v),
                        span,
                    });
                }
                ExprKind::Call { func, args }
            }
            Kind::Field => {
                let base = self.kid(n, 0, "a value")?;
                let base = Box::new(self.expr(base));
                let name = self.ident(&n.text, n.at);
                ExprKind::Field { base, name }
            }
            Kind::Index => {
                let (b, i) = (self.kid(n, 0, "a value")?, self.kid(n, 1, "an index")?);
                ExprKind::Index {
                    base: Box::new(self.expr(b)),
                    index: Box::new(self.expr(i)),
                }
            }
            Kind::Slice => {
                let b = self.kid(n, 0, "a value")?;
                let (lo, hi) = (
                    self.kid(n, 1, "a lower bound")?,
                    self.kid(n, 2, "an upper bound")?,
                );
                ExprKind::Slice {
                    base: Box::new(self.expr(b)),
                    lo: self.opt(lo, |s, x| Ok(Box::new(s.expr(x))))?,
                    hi: self.opt(hi, |s, x| Ok(Box::new(s.expr(x))))?,
                }
            }
            Kind::Paren => ExprKind::Paren(Box::new({
                let k = self.kid(n, 0, "an expression")?;
                self.expr(k)
            })),
            Kind::Unary => {
                let op = match n.text.as_str() {
                    "-" => UnaryOp::Neg,
                    "not" => UnaryOp::Not,
                    "~" => UnaryOp::Invert,
                    _ => return self.malformed(n, "a unary operator"),
                };
                let operand = Box::new({
                    let k = self.kid(n, 0, "an operand")?;
                    self.expr(k)
                });
                let op_span = self.span(n.at);
                ExprKind::Unary {
                    op,
                    op_span,
                    operand,
                }
            }
            Kind::Binary => {
                let Some(op) = binop(&n.text) else {
                    return self.malformed(n, "an operator");
                };
                let (l, r) = (self.kid(n, 0, "an operand")?, self.kid(n, 1, "an operand")?);
                let op_span = self.span(n.at);
                ExprKind::Binary {
                    op,
                    op_span,
                    lhs: Box::new(self.expr(l)),
                    rhs: Box::new(self.expr(r)),
                }
            }
            Kind::List => ExprKind::List(self.exprs(c)),
            Kind::Spread => {
                let k = self.kid(n, 0, "a list")?;
                ExprKind::Spread(Box::new(self.expr(k)))
            }
            Kind::Tuple => ExprKind::Tuple(self.exprs(c)),
            Kind::Dict => ExprKind::Dict(self.exprs(c)),
            Kind::Comp | Kind::DictComp => {
                let elem = Box::new({
                    let k = self.kid(n, 0, "an element")?;
                    self.expr(k)
                });
                let mut clauses = Vec::new();
                for cl in &c[1..] {
                    let span = self.span(cl.at);
                    let x = self.kid(cl, 0, "a clause")?;
                    let x = self.expr(x);
                    clauses.push(match cl.kind {
                        Kind::CompFor => CompClause::For {
                            target: self.bind_targets(
                                &cl.text,
                                span,
                                cl.children.get(1..).unwrap_or(&[]),
                            ),
                            iter: x,
                            span,
                        },
                        Kind::CompIf => CompClause::If { cond: x, span },
                        _ => {
                            self.bad(cl, "a `for` or `if` clause");
                            return Err(());
                        }
                    });
                }
                if n.kind == Kind::DictComp {
                    ExprKind::DictComp { elem, clauses }
                } else {
                    ExprKind::Comprehension { elem, clauses }
                }
            }
            Kind::Cond => {
                let (t, k, o) = (
                    self.kid(n, 0, "a value")?,
                    self.kid(n, 1, "a condition")?,
                    self.kid(n, 2, "a value")?,
                );
                ExprKind::Cond {
                    then: Box::new(self.expr(t)),
                    cond: Box::new(self.expr(k)),
                    otherwise: Box::new(self.expr(o)),
                }
            }
            Kind::Lambda => {
                let ps = self.kid(n, 0, "parameters")?;
                let params = ps
                    .children
                    .iter()
                    .map(|p| self.param(p))
                    .collect::<R<Vec<_>>>()?;
                let ret = self.kid(n, 1, "a return type")?;
                let ret = self.opt(ret, |s, t| Ok(s.ty(t)))?;
                let body = {
                    let k = self.kid(n, 2, "a body")?;
                    self.expr(k)
                };
                let fn_span = self.span(n.at);
                ExprKind::Lambda(Box::new(Lambda {
                    params,
                    ret,
                    body,
                    fn_span,
                }))
            }
            Kind::Error => {
                self.error_node(n);
                return Err(());
            }
            Kind::ErrorExpr => return Err(()),
            _ => return self.malformed(n, "an expression"),
        })
    }

    fn malformed<T>(&mut self, n: &Node, expected: &str) -> R<T> {
        self.bad(n, expected);
        Err(())
    }

    fn spec(&mut self, n: &Node) -> Option<FormatSpec> {
        let parts: Vec<&str> = n.text.split(';').collect();
        let [align, zero, width, grouping, precision] = parts[..] else {
            return None;
        };
        Some(FormatSpec {
            align: match align {
                "<" => Some(Align::Left),
                ">" => Some(Align::Right),
                _ => None,
            },
            zero: zero == "1",
            width: width.parse().ok(),
            grouping: grouping == "1",
            precision: precision.parse().ok(),
            span: self.span(n.at),
        })
    }

    pub(crate) fn param(&mut self, n: &Node) -> R<Param> {
        if n.kind == Kind::Error {
            self.error_node(n);
            return Err(());
        }
        if n.kind != Kind::Param {
            return self.malformed(n, "a parameter");
        }
        let span = self.span(n.at);
        let t = self.kid(n, 0, "a parameter type")?;
        let ty = self.opt(t, |s, t| Ok(s.ty(t)))?;
        let d = self.kid(n, 1, "a parameter default")?;
        let default = self.opt(d, |s, d| Ok(s.expr(d)))?;
        Ok(Param {
            name: Ident {
                name: n.text.clone(),
                span,
            },
            ty,
            default,
            span,
        })
    }

    // ----- types ---------------------------------------------------------------

    pub(crate) fn ty(&mut self, n: &Node) -> TypeExpr {
        if let Some(Ast::Type(t)) = self.restore(n) {
            return t;
        }
        let span = self.span(n.at);
        let kind = self.ty_kind(n).unwrap_or(TypeExprKind::Error);
        TypeExpr { kind, span }
    }

    fn ty_kind(&mut self, n: &Node) -> R<TypeExprKind> {
        Ok(match n.kind {
            Kind::TName | Kind::Name => TypeExprKind::Name {
                name: self.ident(&n.text, n.at),
                args: n.children.iter().map(|c| self.ty(c)).collect(),
            },
            // `Model[X]` in an expression quote, where a type goes.
            Kind::Index => {
                let base = self.kid(n, 0, "a type name")?;
                let index = self.kid(n, 1, "a type argument")?;
                if base.kind != Kind::Name || !base.children.is_empty() {
                    return self.malformed(n, "a type");
                }
                let args = if index.kind == Kind::Tuple {
                    index.children.iter().map(|c| self.ty(c)).collect()
                } else {
                    vec![self.ty(index)]
                };
                TypeExprKind::Name {
                    name: self.ident(&base.text, base.at),
                    args,
                }
            }
            Kind::TNone => TypeExprKind::None,
            Kind::TUnion => TypeExprKind::Union(n.children.iter().map(|c| self.ty(c)).collect()),
            Kind::TFn => {
                let ps = self.kid(n, 0, "parameter types")?;
                let params = ps.children.iter().map(|c| self.ty(c)).collect();
                let ret = Box::new({
                    let k = self.kid(n, 1, "a result type")?;
                    self.ty(k)
                });
                let lends = self.kid(n, 2, "`lends`")?;
                let lends = self.flag(lends);
                let raises = self.kid(n, 3, "`raises`")?;
                let raises = self.opt(raises, |s, r| s.raises(r))?;
                TypeExprKind::Fn {
                    params,
                    ret,
                    lends,
                    raises,
                }
            }
            Kind::TParam => {
                let ty = Box::new({
                    let k = self.kid(n, 0, "a type")?;
                    self.ty(k)
                });
                let d = self.kid(n, 1, "`default`")?;
                let default = self.flag(d);
                TypeExprKind::Param {
                    name: self.ident(&n.text, n.at),
                    ty,
                    default,
                }
            }
            Kind::TParen => TypeExprKind::Paren(Box::new({
                let k = self.kid(n, 0, "a type")?;
                self.ty(k)
            })),
            Kind::TError => TypeExprKind::Error,
            Kind::Error => {
                self.error_node(n);
                return Err(());
            }
            _ => return self.malformed(n, "a type"),
        })
    }

    fn raises(&mut self, n: &Node) -> R<Raises> {
        if n.kind != Kind::Raises {
            return self.malformed(n, "`raises`");
        }
        Ok(Raises {
            types: n.children.iter().map(|c| self.ty(c)).collect(),
            span: self.span(n.at),
        })
    }

    // ----- statements ------------------------------------------------------------

    pub(crate) fn block(&mut self, n: &Node) -> Block {
        let span = self.span(n.at);
        if n.kind != Kind::Block {
            self.bad(n, "a block");
            return Block {
                stmts: Vec::new(),
                span,
            };
        }
        Block {
            stmts: self.stmts(&n.children),
            span,
        }
    }

    /// Statements, with any `stmts` node among them spliced in.
    pub(crate) fn stmts(&mut self, ns: &[Node]) -> Vec<Stmt> {
        let mut out = Vec::new();
        for c in ns {
            if c.kind == Kind::Stmts {
                out.extend(self.stmts(&c.children));
            } else {
                out.push(self.stmt(c));
            }
        }
        out
    }

    /// A target whose tuple names, if it is one, are `names`.
    fn bind_targets(&mut self, text: &str, span: Span, names: &[Node]) -> BindTarget {
        if text == "," {
            let items = names
                .iter()
                .map(|n| {
                    let at = self.span(n.at);
                    self.bind_target(&n.text, at)
                })
                .collect();
            return BindTarget::Tuple(items, span);
        }
        self.bind_target(text, span)
    }

    fn bind_target(&mut self, text: &str, span: Span) -> BindTarget {
        if text == "_" {
            BindTarget::Discard(span)
        } else {
            BindTarget::Name(Ident {
                name: text.to_string(),
                span,
            })
        }
    }

    pub(crate) fn stmt(&mut self, n: &Node) -> Stmt {
        if let Some(Ast::Stmt(s)) = self.restore(n) {
            return s;
        }
        let span = self.span(n.at);
        let kind = self.stmt_kind(n, span).unwrap_or(StmtKind::Error);
        Stmt { kind, span }
    }

    fn stmt_kind(&mut self, n: &Node, span: Span) -> R<StmtKind> {
        let c = &n.children;
        Ok(match n.kind {
            Kind::Let => {
                let t = self.kid(n, 0, "a type")?;
                let ty = self.opt(t, |s, t| Ok(s.ty(t)))?;
                let value = {
                    let k = self.kid(n, 1, "a value")?;
                    self.expr(k)
                };
                let x = self.kid(n, 2, "`except`")?;
                let except = self.opt(x, |s, x| {
                    let b = s.kid(x, 0, "a block")?;
                    let xspan = s.span(x.at);
                    Ok(Box::new(Except {
                        binding: (!x.text.is_empty()).then(|| Ident {
                            name: x.text.clone(),
                            span: xspan,
                        }),
                        block: s.block(b),
                        span: xspan,
                    }))
                })?;
                StmtKind::Let {
                    target: self.bind_targets(&n.text, span, c.get(3..).unwrap_or(&[])),
                    ty,
                    value,
                    except,
                }
            }
            Kind::Return => {
                let e = self.kid(n, 0, "a value")?;
                StmtKind::Return(self.opt(e, |s, e| Ok(s.expr(e)))?)
            }
            Kind::If => {
                let Some((last, branches)) = c.split_last() else {
                    return self.malformed(n, "an `if`");
                };
                let mut bs = Vec::new();
                for b in branches {
                    let cond = {
                        let k = self.kid(b, 0, "a condition")?;
                        self.expr(k)
                    };
                    let body = {
                        let k = self.kid(b, 1, "a block")?;
                        self.block(k)
                    };
                    bs.push(CondBlock {
                        cond,
                        body,
                        span: self.span(b.at),
                    });
                }
                if bs.is_empty() {
                    return self.malformed(n, "an `if` with a branch");
                }
                StmtKind::If {
                    branches: bs,
                    else_body: self.opt(last, |s, b| Ok(s.block(b)))?,
                }
            }
            Kind::Pass => StmtKind::Pass,
            Kind::ExprStmt => StmtKind::Expr({
                let k = self.kid(n, 0, "an expression")?;
                self.expr(k)
            }),
            Kind::Raise => {
                let e = self.kid(n, 0, "a value")?;
                StmtKind::Raise(self.opt(e, |s, e| Ok(s.expr(e)))?)
            }
            Kind::Try => {
                let body = {
                    let k = self.kid(n, 0, "a block")?;
                    self.block(k)
                };
                let mut arms = Vec::new();
                for a in &c[1..] {
                    let p = self.kid(a, 0, "a pattern")?;
                    let pattern = self.opt(p, |s, p| Ok(s.pattern(p)))?;
                    let g = self.kid(a, 1, "a guard")?;
                    let guard = self.opt(g, |s, g| Ok(s.expr(g)))?;
                    let body = {
                        let k = self.kid(a, 2, "a block")?;
                        self.block(k)
                    };
                    arms.push(ExceptArm {
                        pattern,
                        guard,
                        body,
                        span: self.span(a.at),
                    });
                }
                StmtKind::Try {
                    body,
                    arms,
                    try_span: span,
                }
            }
            Kind::Match => {
                let scrutinee = {
                    let k = self.kid(n, 0, "a value")?;
                    self.expr(k)
                };
                let mut arms = Vec::new();
                for a in &c[1..] {
                    let pattern = {
                        let k = self.kid(a, 0, "a pattern")?;
                        self.pattern(k)
                    };
                    let g = self.kid(a, 1, "a guard")?;
                    let guard = self.opt(g, |s, g| Ok(s.expr(g)))?;
                    let body = {
                        let k = self.kid(a, 2, "a block")?;
                        self.block(k)
                    };
                    arms.push(MatchArm {
                        pattern,
                        guard,
                        body,
                        span: self.span(a.at),
                    });
                }
                StmtKind::Match { scrutinee, arms }
            }
            Kind::Yield => StmtKind::Yield {
                target: (!n.text.is_empty()).then(|| self.bind_target(&n.text, span)),
                value: {
                    let k = self.kid(n, 0, "a value")?;
                    self.expr(k)
                },
                yield_span: span,
            },
            Kind::With => StmtKind::With {
                call: {
                    let k = self.kid(n, 0, "a call")?;
                    self.expr(k)
                },
                name: self.bind_target(&n.text, span),
                body: {
                    let k = self.kid(n, 1, "a block")?;
                    self.block(k)
                },
                with_span: span,
            },
            Kind::StmtError => StmtKind::Error,
            Kind::Error => {
                self.error_node(n);
                return Err(());
            }
            _ if super::is_expr_kind(n.kind) => StmtKind::Expr(self.expr(n)),
            _ => return self.malformed(n, "a statement"),
        })
    }

    // ----- patterns --------------------------------------------------------------

    pub(crate) fn pattern(&mut self, n: &Node) -> Pattern {
        if let Some(Ast::Pattern(p)) = self.restore(n) {
            return p;
        }
        let span = self.span(n.at);
        let kind = self.pattern_kind(n).unwrap_or(PatternKind::Error);
        Pattern { kind, span }
    }

    fn patterns(&mut self, ns: &[Node]) -> Vec<Pattern> {
        ns.iter().map(|c| self.pattern(c)).collect()
    }

    fn pattern_kind(&mut self, n: &Node) -> R<PatternKind> {
        Ok(match n.kind {
            Kind::PWild => PatternKind::Wildcard,
            Kind::PBind => PatternKind::Binding(self.ident(&n.text, n.at)),
            Kind::PLit => {
                let l = self.kid(n, 0, "a literal")?;
                PatternKind::Literal(match l.kind {
                    Kind::Int => Literal::Int(l.text.parse().map_err(|_| ())?),
                    Kind::Float => Literal::Float(l.text.parse().map_err(|_| ())?),
                    Kind::Str => Literal::Str(l.text.clone()),
                    Kind::Bool => Literal::Bool(l.text == "True"),
                    _ => return self.malformed(l, "a literal"),
                })
            }
            Kind::PNone => PatternKind::None,
            Kind::PCtor => {
                let ts = self.kid(n, 0, "type arguments")?;
                let targs = self.opt(ts, |s, ts| {
                    Ok(ts.children.iter().map(|t| s.ty(t)).collect())
                })?;
                let a = self.kid(n, 1, "arguments")?;
                let args = self.opt(a, |s, a| {
                    a.children
                        .iter()
                        .map(|p| {
                            let span = s.span(p.at);
                            let pat = {
                                let k = s.kid(p, 0, "a pattern")?;
                                s.pattern(k)
                            };
                            Ok(PatArg {
                                name: (!p.text.is_empty()).then(|| Ident {
                                    name: p.text.clone(),
                                    span,
                                }),
                                pat,
                                span,
                            })
                        })
                        .collect::<R<Vec<_>>>()
                })?;
                PatternKind::Ctor {
                    name: self.ident(&n.text, n.at),
                    targs,
                    args,
                }
            }
            Kind::POr => PatternKind::Or(self.patterns(&n.children)),
            Kind::PAs => PatternKind::As {
                pat: Box::new({
                    let k = self.kid(n, 0, "a pattern")?;
                    self.pattern(k)
                }),
                name: self.ident(&n.text, n.at),
            },
            Kind::PParen => PatternKind::Paren(Box::new({
                let k = self.kid(n, 0, "a pattern")?;
                self.pattern(k)
            })),
            Kind::PTuple => PatternKind::Tuple(self.patterns(&n.children)),
            Kind::PList => {
                let items = self.kid(n, 0, "patterns")?;
                let items = self.patterns(&items.children);
                let r = self.kid(n, 1, "a rest")?;
                let rest = self.opt(r, |s, r| {
                    let span = s.span(r.at);
                    Ok(ListRest {
                        name: (r.text != "_").then(|| Ident {
                            name: r.text.clone(),
                            span,
                        }),
                        span,
                    })
                })?;
                PatternKind::List { items, rest }
            }
            Kind::PError => PatternKind::Error,
            Kind::Error => {
                self.error_node(n);
                return Err(());
            }
            _ => return self.malformed(n, "a pattern"),
        })
    }

    // ----- declarations ------------------------------------------------------------

    fn doc(&mut self, n: &Node) -> Option<DocString> {
        (n.kind == Kind::Doc).then(|| DocString {
            text: n.text.clone(),
            span: self.span(n.at),
        })
    }

    fn field(&mut self, n: &Node) -> R<Field> {
        if n.kind != Kind::Field {
            return self.malformed(n, "a field");
        }
        let span = self.span(n.at);
        let ty = {
            let k = self.kid(n, 0, "a field type")?;
            self.ty(k)
        };
        let d = self.kid(n, 1, "a default")?;
        let default = self.opt(d, |s, d| Ok(s.expr(d)))?;
        let doc = n.children.get(2).and_then(|d| self.doc(d));
        let private = n.children.get(3).and_then(|p| self.flag(p));
        Ok(Field {
            private,
            name: Ident {
                name: n.text.clone(),
                span,
            },
            ty,
            default,
            doc,
            span,
        })
    }

    /// Declarations: one, or the declarations of a `decls` node.
    pub(crate) fn decls(&mut self, n: &Node) -> Vec<Decl> {
        match n.kind {
            Kind::Decls => n.children.iter().flat_map(|c| self.decls(c)).collect(),
            Kind::Error => {
                self.error_node(n);
                Vec::new()
            }
            Kind::Absent => Vec::new(),
            _ => self.decl(n).into_iter().collect(),
        }
    }

    pub(crate) fn decl(&mut self, n: &Node) -> Option<Decl> {
        if let Some(Ast::Decl(d)) = self.restore(n) {
            return Some(*d);
        }
        let head = match n.kind {
            Kind::Def => DeclHead::Def,
            Kind::Record => DeclHead::Record,
            Kind::Property => DeclHead::Property,
            Kind::Type => DeclHead::Type,
            Kind::Value => DeclHead::Value,
            Kind::Enum => DeclHead::Enum,
            Kind::Contract => DeclHead::Contract,
            Kind::Module => DeclHead::Module,
            Kind::Posting => DeclHead::Posting,
            Kind::Use => DeclHead::Form,
            Kind::Macro => DeclHead::Macro,
            Kind::Impl => DeclHead::Impl,
            Kind::Error => {
                self.error_node(n);
                return None;
            }
            _ => {
                self.bad(n, "a declaration");
                return None;
            }
        };
        if n.children.len() != slot::COUNT {
            self.bad(n, "a declaration");
            return None;
        }
        let k = &n.children;
        let span = self.span(n.at);
        let name = Ident {
            name: n.text.clone(),
            span,
        };
        let mut d = crate::pipeline::parser::Parser::empty_decl(head, span, name);
        d.span = span;
        d.doc = self.doc(&k[slot::DOC]);
        for tp in &k[slot::TPARAMS].children {
            let tspan = self.span(tp.at);
            let bound = tp
                .children
                .first()
                .and_then(|b| self.opt(b, |s, b| Ok(s.ty(b))).ok().flatten());
            d.type_params.push(TypeParam {
                name: Ident {
                    name: tp.text.clone(),
                    span: tspan,
                },
                bound,
                span: tspan,
            });
        }
        d.params = self
            .opt(&k[slot::PARAMS], |s, ps| {
                ps.children
                    .iter()
                    .map(|p| s.param(p))
                    .collect::<R<Vec<_>>>()
            })
            .ok()
            .flatten();
        d.ret = self.opt(&k[slot::RET], |s, t| Ok(s.ty(t))).ok().flatten();
        d.lends = self.flag(&k[slot::LENDS]);
        d.raises = self
            .opt(&k[slot::RAISES], |s, r| s.raises(r))
            .ok()
            .flatten();
        d.relation = self
            .opt(&k[slot::RELATION], |s, r| {
                let rspan = s.span(r.at);
                let mut ts = r.children.iter().map(|t| s.ty(t));
                let Some(target) = ts.next() else {
                    return s.malformed(r, "a contract");
                };
                let more = ts.collect();
                Ok(Relation {
                    word: Ident {
                        name: "implements".into(),
                        span: rspan,
                    },
                    target,
                    more,
                    span: rspan,
                })
            })
            .ok()
            .flatten();
        d.value = self.opt(&k[slot::VALUE], |s, t| Ok(s.ty(t))).ok().flatten();
        d.init = self
            .opt(&k[slot::INIT], |s, e| Ok(s.expr(e)))
            .ok()
            .flatten();
        d.private = self.flag(&k[slot::PRIVATE]);
        d.body = self
            .opt(&k[slot::BODY], |s, b| Ok(s.block(b)))
            .ok()
            .flatten();
        for m in &k[slot::MEMBERS].children {
            match m.kind {
                Kind::Field => {
                    if let Ok(f) = self.field(m) {
                        d.members.push(Member::Field(f));
                    }
                }
                Kind::Const => {
                    let cspan = self.span(m.at);
                    if let Some(v) = m.children.first() {
                        let value = self.expr(v);
                        d.members.push(Member::Const(Const {
                            name: Ident {
                                name: m.text.clone(),
                                span: cspan,
                            },
                            value,
                            span: cspan,
                        }));
                    }
                }
                _ => {
                    for x in self.decls(m) {
                        d.members.push(Member::Decl(x));
                    }
                }
            }
        }
        for v in &k[slot::VARIANTS].children {
            let vspan = self.span(v.at);
            let fields = v
                .children
                .first()
                .map(|fs| {
                    fs.children
                        .iter()
                        .filter_map(|f| self.field(f).ok())
                        .collect()
                })
                .unwrap_or_default();
            d.variants.push(Variant {
                name: Ident {
                    name: v.text.clone(),
                    span: vspan,
                },
                fields,
                parens: v.children.get(1).is_some_and(|p| p.kind == Kind::Parens),
                broken: false,
                span: vspan,
            });
        }
        let form = &k[slot::FORM];
        if form.kind == Kind::FormHead {
            let wspan = self.span(form.at);
            let parts = n
                .text
                .split('.')
                .map(|p| Ident {
                    name: p.to_string(),
                    span,
                })
                .collect();
            d.form = Some(FormHead {
                word: Ident {
                    name: form.text.clone(),
                    span: wspan,
                },
                path: ModPath { parts, span },
            });
        }
        d.on = self.opt(&k[slot::ON], |s, e| Ok(s.expr(e))).ok().flatten();
        let derive = &k[slot::DERIVE];
        if derive.kind == Kind::Name {
            d.derive = Some(self.ident(&derive.text, derive.at));
        }
        d.external = self.flag(&k[slot::EXTERNAL]);
        d.stub = self.flag(&k[slot::STUB]);
        Some(d)
    }
}

pub(crate) fn binop(text: &str) -> Option<BinOp> {
    use BinOp::*;
    [
        Add, Sub, Mul, Div, FloorDiv, Mod, Pow, Eq, NotEq, Lt, LtEq, Gt, GtEq, Is, IsNot, In,
        NotIn, And, Or, BitAnd, BitOr,
    ]
    .into_iter()
    .find(|op| op.as_str() == text)
}
