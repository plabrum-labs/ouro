//! The syntax tree as macros see it: AST → [`Node`]. The node kinds are
//! the `Kind` enum in `library/macros.ouro`.

use ouro_rt::macros::Node;
use ouro_rt::syntax::Kind;

use crate::driver::span::Span;
use crate::pipeline::ast::*;

/// Where each node came from, as the `at` the macro sees.
pub(crate) enum Origin {
    /// User code: `at` numbers the spans, and each numbered node remembers
    /// its AST so that a node handed back unchanged is restored exactly.
    User {
        spans: Vec<Span>,
        saved: Vec<Option<Saved>>,
    },
    /// A quote's template, compiled into the macro: `at` is `-offset - 1`.
    Template,
}

/// The AST a numbered node came from, with a hash of its node and how many
/// numbers its subtree used.
pub(crate) struct Saved {
    pub ast: Ast,
    pub hash: u64,
    pub size: usize,
}

#[derive(Clone)]
pub(crate) enum Ast {
    Expr(Expr),
    Stmt(Stmt),
    Decl(Box<Decl>),
    Pattern(Pattern),
    Type(TypeExpr),
}

/// Positions of a declaration node's children.
pub(crate) mod slot {
    pub const DOC: usize = 0;
    pub const TPARAMS: usize = 1;
    pub const PARAMS: usize = 2;
    pub const RET: usize = 3;
    pub const LENDS: usize = 4;
    pub const RAISES: usize = 5;
    pub const RELATION: usize = 6;
    pub const VALUE: usize = 7;
    pub const INIT: usize = 8;
    pub const PRIVATE: usize = 9;
    pub const BODY: usize = 10;
    pub const MEMBERS: usize = 11;
    pub const VARIANTS: usize = 12;
    pub const FORM: usize = 13;
    pub const ON: usize = 14;
    pub const ARGS: usize = 15;
    pub const REST: usize = 16;
    pub const DERIVE: usize = 17;
    pub const EXTERNAL: usize = 18;
    pub const STUB: usize = 19;
    pub const COUNT: usize = 20;
}

pub(crate) fn decl_kind(head: DeclHead) -> Kind {
    match head {
        DeclHead::Form => Kind::Use,
        DeclHead::Impl => Kind::Impl,
        DeclHead::Def => Kind::Def,
        DeclHead::Record => Kind::Record,
        DeclHead::Property => Kind::Property,
        DeclHead::Type => Kind::Type,
        DeclHead::Value => Kind::Value,
        DeclHead::Enum => Kind::Enum,
        DeclHead::Contract => Kind::Contract,
        DeclHead::Module => Kind::Module,
        DeclHead::Posting => Kind::Posting,
        DeclHead::Macro => Kind::Macro,
        DeclHead::Hole => Kind::Hole,
    }
}

pub(crate) fn hash(n: &Node) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    mix(n.kind.name().as_bytes());
    mix(n.text.as_bytes());
    mix(&n.at.to_le_bytes());
    for c in &n.children {
        mix(&hash(c).to_le_bytes());
    }
    h
}

pub(crate) struct Enc {
    pub origin: Origin,
}

fn absent() -> Node {
    Node::leaf(Kind::Absent, "", -1)
}

impl Enc {
    pub(crate) fn user() -> Enc {
        Enc {
            origin: Origin::User {
                spans: Vec::new(),
                saved: Vec::new(),
            },
        }
    }

    pub(crate) fn template() -> Enc {
        Enc {
            origin: Origin::Template,
        }
    }

    fn at(&mut self, span: Span) -> i64 {
        match &mut self.origin {
            Origin::User { spans, saved } => {
                spans.push(span);
                saved.push(None);
                spans.len() as i64 - 1
            }
            Origin::Template => -(span.start as i64) - 1,
        }
    }

    fn next(&self) -> usize {
        match &self.origin {
            Origin::User { spans, .. } => spans.len(),
            Origin::Template => 0,
        }
    }

    fn save(&mut self, n: &Node, start: usize, ast: impl FnOnce() -> Ast) {
        if let Origin::User { spans, saved } = &mut self.origin {
            if n.at >= 0 {
                saved[n.at as usize] = Some(Saved {
                    ast: ast(),
                    hash: hash(n),
                    size: spans.len() - start,
                });
            }
        }
    }

    pub(crate) fn node(&mut self, kind: Kind, text: &str, span: Span, children: Vec<Node>) -> Node {
        let at = self.at(span);
        Node::new(kind, text, children, at)
    }

    pub(crate) fn arm(&mut self, a: &MatchArm) -> Node {
        if let Some(i) = a.hole() {
            return self.node(Kind::Hole, &i.to_string(), a.span, Vec::new());
        }
        let p = self.pattern(&a.pattern);
        let g = self.opt(&a.guard, |s, g| s.expr(g));
        let b = self.block(&a.body);
        self.node(Kind::Case, "", a.span, vec![p, g, b])
    }

    pub(crate) fn arg(&mut self, a: &Arg) -> Node {
        let name = a.name.as_ref().map_or(String::new(), |n| n.name.clone());
        let v = self.expr(&a.value);
        self.node(Kind::Arg, &name, a.span, vec![v])
    }

    fn opt<T>(&mut self, x: &Option<T>, f: impl FnOnce(&mut Self, &T) -> Node) -> Node {
        match x {
            Some(x) => f(self, x),
            None => absent(),
        }
    }

    fn flag(&mut self, kind: Kind, span: Option<Span>) -> Node {
        match span {
            Some(s) => self.node(kind, "", s, Vec::new()),
            None => absent(),
        }
    }

    // ----- expressions ---------------------------------------------------------

    pub(crate) fn expr(&mut self, e: &Expr) -> Node {
        let start = self.next();
        let at = self.at(e.span);
        let (kind, text, children): (Kind, String, Vec<Node>) = match &e.kind {
            ExprKind::Int(v) => (Kind::Int, v.to_string(), Vec::new()),
            ExprKind::Float(v) => (Kind::Float, format!("{v:?}"), Vec::new()),
            ExprKind::Str(s) => (Kind::Str, s.clone(), Vec::new()),
            ExprKind::Bool(b) => (
                Kind::Bool,
                if *b { "True" } else { "False" }.into(),
                Vec::new(),
            ),
            ExprKind::None => (Kind::NoneLit, String::new(), Vec::new()),
            ExprKind::Name(n) => (Kind::Name, n.clone(), Vec::new()),
            ExprKind::FStr(parts) => {
                let kids = parts
                    .iter()
                    .map(|p| match p {
                        FStrPart::Lit { value, span } => {
                            self.node(Kind::FstrLit, value, *span, Vec::new())
                        }
                        FStrPart::Expr(x, spec) => {
                            let x = self.expr(x);
                            let spec = self.opt(spec, |s, spec| s.spec(spec));
                            Node::new(Kind::FstrExpr, "", vec![x, spec], -1)
                        }
                    })
                    .collect();
                (Kind::Fstr, String::new(), kids)
            }
            ExprKind::Call { func, args } => {
                let mut kids = vec![self.expr(func)];
                for a in args {
                    kids.push(self.arg(a));
                }
                (Kind::Call, String::new(), kids)
            }
            ExprKind::Field { base, name } => {
                (Kind::Field, name.name.clone(), vec![self.expr(base)])
            }
            ExprKind::Index { base, index } => (
                Kind::Index,
                String::new(),
                vec![self.expr(base), self.expr(index)],
            ),
            ExprKind::Slice { base, lo, hi } => (
                Kind::Slice,
                String::new(),
                vec![
                    self.expr(base),
                    self.opt(lo, |s, x| s.expr(x)),
                    self.opt(hi, |s, x| s.expr(x)),
                ],
            ),
            ExprKind::Paren(x) => (Kind::Paren, String::new(), vec![self.expr(x)]),
            ExprKind::Unary { op, operand, .. } => {
                let op = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "not",
                    UnaryOp::Invert => "~",
                };
                (Kind::Unary, op.into(), vec![self.expr(operand)])
            }
            ExprKind::Binary { op, lhs, rhs, .. } => (
                Kind::Binary,
                op.as_str().into(),
                vec![self.expr(lhs), self.expr(rhs)],
            ),
            ExprKind::List(items) => (
                Kind::List,
                String::new(),
                items.iter().map(|x| self.expr(x)).collect(),
            ),
            ExprKind::Spread(x) => (Kind::Spread, String::new(), vec![self.expr(x)]),
            ExprKind::Tuple(items) => (
                Kind::Tuple,
                String::new(),
                items.iter().map(|x| self.expr(x)).collect(),
            ),
            ExprKind::Dict(items) => (
                Kind::Dict,
                String::new(),
                items.iter().map(|x| self.expr(x)).collect(),
            ),
            ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
                let mut kids = vec![self.expr(elem)];
                for c in clauses {
                    kids.push(match c {
                        CompClause::For { target, iter, span } => {
                            let t = Self::target(target);
                            let mut kids = vec![self.expr(iter)];
                            kids.extend(self.target_names(target));
                            self.node(Kind::CompFor, &t, *span, kids)
                        }
                        CompClause::If { cond, span } => {
                            let c = self.expr(cond);
                            self.node(Kind::CompIf, "", *span, vec![c])
                        }
                    });
                }
                let kind = if matches!(e.kind, ExprKind::DictComp { .. }) {
                    Kind::DictComp
                } else {
                    Kind::Comp
                };
                (kind, String::new(), kids)
            }
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => (
                Kind::Cond,
                String::new(),
                vec![self.expr(then), self.expr(cond), self.expr(otherwise)],
            ),
            ExprKind::Lambda(l) => {
                let params = l.params.iter().map(|p| self.param(p)).collect();
                let params = Node::new(Kind::Params, "", params, -1);
                let ret = self.opt(&l.ret, |s, t| s.ty(t));
                (
                    Kind::Lambda,
                    String::new(),
                    vec![params, ret, self.expr(&l.body)],
                )
            }
            ExprKind::Hole(i) => (Kind::Hole, i.to_string(), Vec::new()),
            ExprKind::Quote(_) => (Kind::Quote, String::new(), Vec::new()),
            ExprKind::Error => (Kind::ErrorExpr, String::new(), Vec::new()),
        };
        let n = Node::new(kind, &text, children, at);
        self.save(&n, start, || Ast::Expr(e.clone()));
        n
    }

    fn spec(&mut self, s: &FormatSpec) -> Node {
        let align = match s.align {
            Some(Align::Left) => "<",
            Some(Align::Right) => ">",
            None => "",
        };
        let text = format!(
            "{align};{};{};{};{}",
            u8::from(s.zero),
            s.width.map_or(String::new(), |w| w.to_string()),
            u8::from(s.grouping),
            s.precision.map_or(String::new(), |p| p.to_string())
        );
        self.node(Kind::Spec, &text, s.span, Vec::new())
    }

    pub(crate) fn param(&mut self, p: &Param) -> Node {
        if let (Some(i), None, None) = (ident_hole(&p.name.name), &p.ty, &p.default) {
            return self.node(Kind::Hole, &i.to_string(), p.span, Vec::new());
        }
        let t = self.opt(&p.ty, |s, t| s.ty(t));
        let d = self.opt(&p.default, |s, d| s.expr(d));
        self.node(Kind::Param, &p.name.name, p.span, vec![t, d])
    }

    // ----- types ---------------------------------------------------------------

    pub(crate) fn ty(&mut self, t: &TypeExpr) -> Node {
        let start = self.next();
        let at = self.at(t.span);
        let (kind, text, children): (Kind, String, Vec<Node>) = match &t.kind {
            TypeExprKind::Name { name, args } => (
                Kind::TName,
                name.name.clone(),
                args.iter().map(|a| self.ty(a)).collect(),
            ),
            TypeExprKind::None => (Kind::TNone, String::new(), Vec::new()),
            TypeExprKind::Union(ts) => (
                Kind::TUnion,
                String::new(),
                ts.iter().map(|a| self.ty(a)).collect(),
            ),
            TypeExprKind::Fn {
                params,
                ret,
                lends,
                raises,
            } => {
                let ps = params.iter().map(|a| self.ty(a)).collect();
                let ps = Node::new(Kind::Types, "", ps, -1);
                let r = self.ty(ret);
                let l = self.flag(Kind::Lends, *lends);
                let x = self.opt(raises, |s, r| s.raises(r));
                (Kind::TFn, String::new(), vec![ps, r, l, x])
            }
            TypeExprKind::Param { name, ty, default } => {
                let t = self.ty(ty);
                let d = self.flag(Kind::HasDefault, *default);
                (Kind::TParam, name.name.clone(), vec![t, d])
            }
            TypeExprKind::Paren(x) => (Kind::TParen, String::new(), vec![self.ty(x)]),
            TypeExprKind::Hole(i) => (Kind::THole, i.to_string(), Vec::new()),
            TypeExprKind::Error => (Kind::TError, String::new(), Vec::new()),
        };
        let n = Node::new(kind, &text, children, at);
        self.save(&n, start, || Ast::Type(t.clone()));
        n
    }

    fn raises(&mut self, r: &Raises) -> Node {
        let ts = r.types.iter().map(|t| self.ty(t)).collect();
        self.node(Kind::Raises, "", r.span, ts)
    }

    // ----- statements ------------------------------------------------------------

    pub(crate) fn block(&mut self, b: &Block) -> Node {
        let at = self.at(b.span);
        let stmts = b.stmts.iter().map(|s| self.stmt(s)).collect();
        Node::new(Kind::Block, "", stmts, at)
    }

    fn target(t: &BindTarget) -> String {
        match t {
            BindTarget::Name(n) => n.name.clone(),
            BindTarget::Discard(_) => "_".into(),
            BindTarget::Tuple(..) => ",".into(),
        }
    }

    /// A tuple target's text is `,` and each name is a node of its own, so
    /// every name keeps its position.
    fn target_names(&mut self, t: &BindTarget) -> Vec<Node> {
        match t {
            BindTarget::Tuple(items, _) => items
                .iter()
                .map(|i| self.node(Kind::Name, &Self::target(i), i.span(), Vec::new()))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn stmt(&mut self, st: &Stmt) -> Node {
        let start = self.next();
        let at = self.at(st.span);
        let (kind, text, children): (Kind, String, Vec<Node>) = match &st.kind {
            StmtKind::Let {
                target,
                ty,
                value,
                except,
            } => {
                let t = self.opt(ty, |s, t| s.ty(t));
                let v = self.expr(value);
                let x = self.opt(except, |s, x| {
                    let b = s.block(&x.block);
                    let name = x.binding.as_ref().map_or(String::new(), |n| n.name.clone());
                    s.node(Kind::Except, &name, x.span, vec![b])
                });
                let mut kids = vec![t, v, x];
                kids.extend(self.target_names(target));
                (Kind::Let, Self::target(target), kids)
            }
            StmtKind::Return(e) => (
                Kind::Return,
                String::new(),
                vec![self.opt(e, |s, e| s.expr(e))],
            ),
            StmtKind::If {
                branches,
                else_body,
            } => {
                let mut kids: Vec<Node> = branches
                    .iter()
                    .map(|b| {
                        let c = self.expr(&b.cond);
                        let body = self.block(&b.body);
                        self.node(Kind::Branch, "", b.span, vec![c, body])
                    })
                    .collect();
                kids.push(self.opt(else_body, |s, b| s.block(b)));
                (Kind::If, String::new(), kids)
            }
            StmtKind::Pass => (Kind::Pass, String::new(), Vec::new()),
            StmtKind::Expr(e) => (Kind::ExprStmt, String::new(), vec![self.expr(e)]),
            StmtKind::Raise(e) => (
                Kind::Raise,
                String::new(),
                vec![self.opt(e, |s, e| s.expr(e))],
            ),
            StmtKind::Try { body, arms, .. } => {
                let mut kids = vec![self.block(body)];
                for a in arms {
                    let p = self.opt(&a.pattern, |s, p| s.pattern(p));
                    let g = self.opt(&a.guard, |s, g| s.expr(g));
                    let b = self.block(&a.body);
                    kids.push(self.node(Kind::ExceptArm, "", a.span, vec![p, g, b]));
                }
                (Kind::Try, String::new(), kids)
            }
            StmtKind::Match { scrutinee, arms } => {
                let mut kids = vec![self.expr(scrutinee)];
                for a in arms {
                    kids.push(self.arm(a));
                }
                (Kind::Match, String::new(), kids)
            }
            StmtKind::Yield { target, value, .. } => {
                let t = target.as_ref().map_or(String::new(), Self::target);
                (Kind::Yield, t, vec![self.expr(value)])
            }
            StmtKind::With {
                call, name, body, ..
            } => (
                Kind::With,
                Self::target(name),
                vec![self.expr(call), self.block(body)],
            ),
            StmtKind::Error => (Kind::StmtError, String::new(), Vec::new()),
        };
        let n = Node::new(kind, &text, children, at);
        self.save(&n, start, || Ast::Stmt(st.clone()));
        n
    }

    // ----- patterns --------------------------------------------------------------

    pub(crate) fn pattern(&mut self, p: &Pattern) -> Node {
        let start = self.next();
        let at = self.at(p.span);
        let (kind, text, children): (Kind, String, Vec<Node>) = match &p.kind {
            PatternKind::Wildcard => (Kind::PWild, String::new(), Vec::new()),
            PatternKind::Binding(n) => (Kind::PBind, n.name.clone(), Vec::new()),
            PatternKind::Literal(l) => {
                let (k, t) = match l {
                    Literal::Int(v) => (Kind::Int, v.to_string()),
                    Literal::Float(v) => (Kind::Float, format!("{v:?}")),
                    Literal::Str(s) => (Kind::Str, s.clone()),
                    Literal::Bool(b) => (Kind::Bool, if *b { "True" } else { "False" }.to_string()),
                };
                (Kind::PLit, String::new(), vec![Node::leaf(k, &t, -1)])
            }
            PatternKind::None => (Kind::PNone, String::new(), Vec::new()),
            PatternKind::Ctor { name, targs, args } => {
                let ts = self.opt(targs, |s, ts| {
                    Node::new(Kind::Types, "", ts.iter().map(|t| s.ty(t)).collect(), -1)
                });
                let args = self.opt(args, |s, args| {
                    let kids = args
                        .iter()
                        .map(|a| {
                            let n = a.name.as_ref().map_or(String::new(), |n| n.name.clone());
                            let p = s.pattern(&a.pat);
                            s.node(Kind::Parg, &n, a.span, vec![p])
                        })
                        .collect();
                    Node::new(Kind::Pargs, "", kids, -1)
                });
                (Kind::PCtor, name.name.clone(), vec![ts, args])
            }
            PatternKind::Or(ps) => (
                Kind::POr,
                String::new(),
                ps.iter().map(|p| self.pattern(p)).collect(),
            ),
            PatternKind::As { pat, name } => {
                (Kind::PAs, name.name.clone(), vec![self.pattern(pat)])
            }
            PatternKind::Paren(x) => (Kind::PParen, String::new(), vec![self.pattern(x)]),
            PatternKind::Tuple(ps) => (
                Kind::PTuple,
                String::new(),
                ps.iter().map(|p| self.pattern(p)).collect(),
            ),
            PatternKind::List { items, rest } => {
                let items = Node::new(
                    Kind::Patterns,
                    "",
                    items.iter().map(|p| self.pattern(p)).collect(),
                    -1,
                );
                let rest = self.opt(rest, |s, r| {
                    let n = r.name.as_ref().map_or("_".to_string(), |n| n.name.clone());
                    s.node(Kind::Rest, &n, r.span, Vec::new())
                });
                (Kind::PList, String::new(), vec![items, rest])
            }
            PatternKind::Error => (Kind::PError, String::new(), Vec::new()),
        };
        let n = Node::new(kind, &text, children, at);
        self.save(&n, start, || Ast::Pattern(p.clone()));
        n
    }

    // ----- declarations ------------------------------------------------------------

    fn doc(&mut self, d: &Option<DocString>) -> Node {
        self.opt(d, |s, d| s.node(Kind::Doc, &d.text, d.span, Vec::new()))
    }

    fn field(&mut self, f: &Field) -> Node {
        let t = self.ty(&f.ty);
        let d = self.opt(&f.default, |s, d| s.expr(d));
        let doc = self.doc(&f.doc);
        let p = self.flag(Kind::Private, f.private);
        self.node(Kind::Field, &f.name.name, f.span, vec![t, d, doc, p])
    }

    /// The use of an operator or clause macro: `a and b`, `elif c: body`.
    pub(crate) fn clause_use(
        &mut self,
        name: &str,
        span: Span,
        args: Vec<Node>,
        body: Option<Node>,
        rest: Option<Node>,
    ) -> Node {
        let mut kids: Vec<Node> = (0..slot::COUNT).map(|_| absent()).collect();
        kids[slot::TPARAMS] = Node::new(Kind::Tparams, "", Vec::new(), -1);
        kids[slot::PARAMS] = Node::new(Kind::Params, "", Vec::new(), -1);
        kids[slot::MEMBERS] = Node::new(Kind::Members, "", Vec::new(), -1);
        kids[slot::VARIANTS] = Node::new(Kind::Variants, "", Vec::new(), -1);
        kids[slot::ARGS] = Node::new(Kind::Args, "", args, -1);
        if let Some(b) = body {
            kids[slot::BODY] = b;
        }
        if let Some(r) = rest {
            kids[slot::REST] = r;
        }
        self.node(Kind::Use, name, span, kids)
    }

    /// The use of an expression macro: `name(args)` or `recv.name(args)`.
    pub(crate) fn expr_use(
        &mut self,
        name: &str,
        call: &Expr,
        recv: Option<&Expr>,
        args: &[Arg],
    ) -> Node {
        let mut kids: Vec<Node> = (0..slot::COUNT).map(|_| absent()).collect();
        kids[slot::TPARAMS] = Node::new(Kind::Tparams, "", Vec::new(), -1);
        kids[slot::MEMBERS] = Node::new(Kind::Members, "", Vec::new(), -1);
        kids[slot::VARIANTS] = Node::new(Kind::Variants, "", Vec::new(), -1);
        if let Some(r) = recv {
            kids[slot::ON] = self.expr(r);
        }
        let mut positional = Vec::new();
        let mut settings = Vec::new();
        for a in args {
            let v = self.expr(&a.value);
            match &a.name {
                Some(n) => {
                    settings.push(self.node(Kind::Param, &n.name, a.value.span, vec![absent(), v]))
                }
                None => positional.push(v),
            }
        }
        kids[slot::PARAMS] = Node::new(Kind::Params, "", settings, -1);
        kids[slot::ARGS] = Node::new(Kind::Args, "", positional, -1);
        self.node(Kind::Use, name, call.span, kids)
    }

    pub(crate) fn member(&mut self, m: &Member) -> Node {
        match m {
            Member::Field(f) => self.field(f),
            Member::Decl(x) => self.decl(x),
            Member::Const(c) => {
                let v = self.expr(&c.value);
                self.node(Kind::Const, &c.name.name, c.span, vec![v])
            }
        }
    }

    pub(crate) fn decl(&mut self, d: &Decl) -> Node {
        if d.head == DeclHead::Hole {
            let i = ident_hole(&d.name.name).unwrap_or(0);
            return self.node(Kind::Hole, &i.to_string(), d.span, Vec::new());
        }
        let start = self.next();
        let at = self.at(d.span);
        let mut kids = Vec::with_capacity(slot::COUNT);
        kids.push(self.doc(&d.doc));
        let tps = d
            .type_params
            .iter()
            .map(|tp| {
                let b = self.opt(&tp.bound, |s, b| s.ty(b));
                self.node(Kind::Tparam, &tp.name.name, tp.span, vec![b])
            })
            .collect();
        kids.push(Node::new(Kind::Tparams, "", tps, -1));
        kids.push(self.opt(&d.params, |s, ps| {
            Node::new(
                Kind::Params,
                "",
                ps.iter().map(|p| s.param(p)).collect(),
                -1,
            )
        }));
        kids.push(self.opt(&d.ret, |s, t| s.ty(t)));
        kids.push(self.flag(Kind::Lends, d.lends));
        kids.push(self.opt(&d.raises, |s, r| s.raises(r)));
        kids.push(self.opt(&d.relation, |s, r| {
            let ts = r.targets().map(|t| s.ty(t)).collect();
            s.node(Kind::Implements, "", r.span, ts)
        }));
        kids.push(self.opt(&d.value, |s, t| s.ty(t)));
        kids.push(self.opt(&d.init, |s, e| s.expr(e)));
        kids.push(self.flag(Kind::Private, d.private));
        kids.push(self.opt(&d.body, |s, b| s.block(b)));
        let members = d.members.iter().map(|m| self.member(m)).collect();
        kids.push(Node::new(Kind::Members, "", members, -1));
        let variants = d
            .variants
            .iter()
            .map(|v| {
                let fs = v.fields.iter().map(|f| self.field(f)).collect();
                let fs = Node::new(Kind::Fields, "", fs, -1);
                let parens = if v.parens {
                    Node::leaf(Kind::Parens, "", -1)
                } else {
                    absent()
                };
                self.node(Kind::Variant, &v.name.name, v.span, vec![fs, parens])
            })
            .collect();
        kids.push(Node::new(Kind::Variants, "", variants, -1));
        kids.push(self.opt(&d.form, |s, f| {
            s.node(Kind::FormHead, &f.word.name, f.word.span, Vec::new())
        }));
        kids.push(self.opt(&d.on, |s, e| s.expr(e)));
        kids.push(Node::new(Kind::Args, "", Vec::new(), -1));
        kids.push(absent());
        kids.push(self.opt(&d.derive, |s, m| {
            s.node(Kind::Name, &m.name, m.span, Vec::new())
        }));
        kids.push(self.flag(Kind::Extern, d.external));
        kids.push(self.flag(Kind::Stub, d.stub));
        let n = Node::new(decl_kind(d.head), &d.name.name, kids, at);
        self.save(&n, start, || Ast::Decl(Box::new(d.clone())));
        n
    }
}
