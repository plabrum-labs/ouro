//! Syntax tree → AST, the inverse of [`super::lower`]. The tree must be
//! valid (`ouro_rt::syntax::validate`): the views assume its shape.

use ouro_rt::syntax::view as v;
use ouro_rt::syntax::View;
use ouro_rt::syntax::{Kind, Node};

use super::*;

fn ident(n: v::Name) -> Ident {
    Ident {
        name: n.text().to_string(),
        span: n.span(),
    }
}

/// A keyword's span, or `fallback` when the node has none (a macro made it).
fn kw(k: Option<v::Keyword>, fallback: Span) -> Span {
    k.map_or(fallback, |k| k.span())
}

fn hole_index(text: &str) -> usize {
    text.parse().unwrap_or(0)
}

pub fn expr(n: &Node) -> Expr {
    expr_of(v::Expr::of(n))
}

fn boxed(e: v::Expr) -> Box<Expr> {
    Box::new(expr_of(e))
}

fn expr_of(e: v::Expr) -> Expr {
    let span = e.span();
    let kind = match e {
        v::Expr::Int(x) => ExprKind::Int(x.text().parse().unwrap_or(0)),
        v::Expr::Float(x) => ExprKind::Float(x.text().parse().unwrap_or(0.0)),
        v::Expr::Str(x) => ExprKind::Str(x.text().to_string()),
        v::Expr::Bool(x) => ExprKind::Bool(x.text() == "True"),
        v::Expr::NoneLit(_) => ExprKind::None,
        v::Expr::Name(x) => ExprKind::Name(x.text().to_string()),
        v::Expr::Fstr(x) => ExprKind::FStr(
            x.parts()
                .map(|p| match p {
                    v::FstrPart::FstrLit(l) => FStrPart::Lit {
                        value: l.text().to_string(),
                        span: l.span(),
                    },
                    v::FstrPart::FstrExpr(f) => {
                        FStrPart::Expr(expr_of(f.expr()), f.spec().and_then(format_spec))
                    }
                })
                .collect(),
        ),
        v::Expr::Call(c) => ExprKind::Call {
            func: boxed(c.func()),
            args: c.args().map(arg_of).collect(),
        },
        v::Expr::Attr(a) => ExprKind::Field {
            base: boxed(a.base()),
            name: ident(a.name()),
        },
        v::Expr::Index(x) => ExprKind::Index {
            base: boxed(x.base()),
            index: boxed(x.index()),
        },
        v::Expr::Slice(x) => ExprKind::Slice {
            base: boxed(x.base()),
            lo: x.lo().map(boxed),
            hi: x.hi().map(boxed),
        },
        v::Expr::Paren(x) => ExprKind::Paren(boxed(x.inner())),
        v::Expr::Unary(u) => ExprKind::Unary {
            op: match u.op().text() {
                "not" => UnaryOp::Not,
                "~" => UnaryOp::Invert,
                _ => UnaryOp::Neg,
            },
            op_span: u.op().span(),
            operand: boxed(u.operand()),
        },
        v::Expr::Binary(b) => ExprKind::Binary {
            op: binop(b.op().text()).unwrap_or(BinOp::Add),
            op_span: b.op().span(),
            lhs: boxed(b.lhs()),
            rhs: boxed(b.rhs()),
        },
        v::Expr::List(x) => ExprKind::List(x.items().map(expr_of).collect()),
        v::Expr::Tuple(x) => ExprKind::Tuple(x.items().map(expr_of).collect()),
        v::Expr::Spread(x) => ExprKind::Spread(boxed(x.inner())),
        v::Expr::Dict(x) => ExprKind::Dict(x.items().map(expr_of).collect()),
        v::Expr::Comp(c) => ExprKind::Comprehension {
            elem: boxed(c.elem()),
            clauses: c.clauses().map(clause).collect(),
        },
        v::Expr::DictComp(c) => ExprKind::DictComp {
            elem: boxed(c.elem()),
            clauses: c.clauses().map(clause).collect(),
        },
        v::Expr::Cond(c) => ExprKind::Cond {
            then: boxed(c.then()),
            cond: boxed(c.cond()),
            otherwise: boxed(c.otherwise()),
        },
        v::Expr::Lambda(l) => ExprKind::Lambda(Box::new(Lambda {
            params: l.params().items().map(param_of).collect(),
            ret: l.ret().map(ty_of),
            body: expr_of(l.body()),
            fn_span: kw(l.kw(), span),
        })),
        v::Expr::Quote(q) => ExprKind::Quote(Box::new(Quote {
            body: match q.body() {
                v::QuoteBody::Expr(e) => QuoteBody::Expr(expr_of(e)),
                v::QuoteBody::Arg(a) => QuoteBody::Arg(arg_of(a)),
                v::QuoteBody::Case(c) => QuoteBody::Arm(Box::new(arm_of(v::Arm::Case(c)))),
                v::QuoteBody::Stmts(s) => QuoteBody::Stmts(s.items().map(stmt_of).collect()),
                v::QuoteBody::Decls(d) => {
                    QuoteBody::Decls(d.items().filter_map(member_of).collect())
                }
            },
            holes: q
                .holes()
                .map(|h| Hole {
                    expr: expr_of(h.expr()),
                    splice: h.splice().is_some(),
                    span: h.span(),
                })
                .collect(),
            kw_span: kw(q.kw(), span),
        })),
        v::Expr::Hole(h) => ExprKind::Hole(hole_index(h.text())),
        v::Expr::ErrorExpr(_) => ExprKind::Error,
    };
    Expr { kind, span }
}

fn format_spec(n: v::Spec) -> Option<FormatSpec> {
    let parts: Vec<&str> = n.text().split(';').collect();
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
        span: n.span(),
    })
}

pub fn binop(text: &str) -> Option<BinOp> {
    use BinOp::*;
    [
        Add, Sub, Mul, Div, FloorDiv, Mod, Pow, Eq, NotEq, Lt, LtEq, Gt, GtEq, Is, IsNot, In,
        NotIn, And, Or, BitAnd, BitOr,
    ]
    .into_iter()
    .find(|op| op.as_str() == text)
}

pub fn arg(n: &Node) -> Arg {
    arg_of(v::Arg(n))
}

fn arg_of(a: v::Arg) -> Arg {
    Arg {
        name: a.name().map(ident),
        value: expr_of(a.value()),
        span: a.span(),
    }
}

fn clause(c: v::Clause) -> CompClause {
    match c {
        v::Clause::CompFor(f) => CompClause::For {
            target: target_of(f.target()),
            iter: expr_of(f.iter()),
            span: f.span(),
        },
        v::Clause::CompIf(i) => CompClause::If {
            cond: expr_of(i.cond()),
            span: i.span(),
        },
    }
}

fn target_of(t: v::Target) -> BindTarget {
    match t {
        v::Target::Name(n) => BindTarget::Name(ident(n)),
        v::Target::Discard(d) => BindTarget::Discard(d.span()),
        v::Target::Targets(ts) => BindTarget::Tuple(ts.items().map(target_of).collect(), ts.span()),
    }
}

fn param_of(p: v::ParamItem) -> Param {
    match p {
        v::ParamItem::Param(p) => Param {
            name: ident(p.name()),
            ty: p.ty().map(ty_of),
            default: p.default().map(expr_of),
            span: p.span(),
        },
        v::ParamItem::Hole(h) => Param {
            name: Ident {
                name: format!("{{{}}}", h.text()),
                span: h.span(),
            },
            ty: None,
            default: None,
            span: h.span(),
        },
    }
}

// ----- types -----------------------------------------------------------------

pub fn ty(n: &Node) -> TypeExpr {
    ty_of(v::TypeExpr::of(n))
}

fn ty_of(t: v::TypeExpr) -> TypeExpr {
    let span = t.span();
    let kind = match t {
        v::TypeExpr::TName(n) => TypeExprKind::Name {
            name: ident(n.name()),
            args: n.args().map(ty_of).collect(),
        },
        v::TypeExpr::TNone(_) => TypeExprKind::None,
        v::TypeExpr::TUnion(u) => TypeExprKind::Union(u.members().map(ty_of).collect()),
        v::TypeExpr::TFn(f) => TypeExprKind::Fn {
            params: f.params().items().map(ty_of).collect(),
            ret: Box::new(ty_of(f.ret())),
            lends: f.lends().map(|l| l.span()),
            raises: f.raises().map(raises_of),
        },
        v::TypeExpr::TParen(p) => TypeExprKind::Paren(Box::new(ty_of(p.inner()))),
        v::TypeExpr::TParam(p) => TypeExprKind::Param {
            name: ident(p.name()),
            ty: Box::new(ty_of(p.ty())),
            default: p.default().map(|d| d.span()),
        },
        v::TypeExpr::THole(h) => TypeExprKind::Hole(hole_index(h.text())),
        v::TypeExpr::TError(_) => TypeExprKind::Error,
    };
    TypeExpr { kind, span }
}

fn raises_of(r: v::Raises) -> Raises {
    Raises {
        types: r.types().map(ty_of).collect(),
        span: r.span(),
    }
}

// ----- statements ------------------------------------------------------------

pub fn block(n: &Node) -> Block {
    block_of(v::Block(n))
}

fn block_of(b: v::Block) -> Block {
    Block {
        stmts: b.stmts().map(stmt_of).collect(),
        span: b.span(),
    }
}

pub fn stmt(n: &Node) -> Stmt {
    stmt_of(v::Stmt::of(n))
}

fn stmt_of(st: v::Stmt) -> Stmt {
    let span = st.span();
    let kind = match st {
        v::Stmt::Let(l) => StmtKind::Let {
            target: target_of(l.target()),
            ty: l.ty().map(ty_of),
            value: expr_of(l.value()),
            except: l.except().map(|x| {
                Box::new(Except {
                    binding: x.binding().map(ident),
                    block: block_of(x.block()),
                    span: x.span(),
                })
            }),
        },
        v::Stmt::Return(r) => StmtKind::Return(r.value().map(expr_of)),
        v::Stmt::If(i) => StmtKind::If {
            branches: i
                .branches()
                .map(|b| CondBlock {
                    cond: expr_of(b.cond()),
                    body: block_of(b.body()),
                    span: b.span(),
                })
                .collect(),
            else_body: i.else_body().map(block_of),
        },
        v::Stmt::Pass(_) => StmtKind::Pass,
        v::Stmt::ExprStmt(e) => StmtKind::Expr(expr_of(e.expr())),
        v::Stmt::Raise(r) => StmtKind::Raise(r.value().map(expr_of)),
        v::Stmt::Try(t) => StmtKind::Try {
            body: block_of(t.body()),
            arms: t
                .arms()
                .map(|a| ExceptArm {
                    pattern: a.pattern().map(pattern_of),
                    guard: a.guard().map(expr_of),
                    body: block_of(a.body()),
                    span: a.span(),
                })
                .collect(),
            try_span: kw(t.kw(), span),
        },
        v::Stmt::Match(m) => StmtKind::Match {
            scrutinee: expr_of(m.scrutinee()),
            arms: m.arms().map(arm_of).collect(),
        },
        v::Stmt::Yield(y) => StmtKind::Yield {
            target: y.target().map(target_of),
            value: expr_of(y.value()),
            yield_span: kw(y.kw(), span),
        },
        v::Stmt::With(w) => StmtKind::With {
            call: expr_of(w.call()),
            name: target_of(w.target()),
            body: block_of(w.body()),
            with_span: kw(w.kw(), span),
        },
        v::Stmt::StmtError(_) => StmtKind::Error,
    };
    Stmt { kind, span }
}

fn arm_of(a: v::Arm) -> MatchArm {
    match a {
        v::Arm::Case(c) => MatchArm {
            pattern: pattern_of(c.pattern()),
            guard: c.guard().map(expr_of),
            body: block_of(c.body()),
            span: c.span(),
        },
        v::Arm::Hole(h) => {
            let span = h.span();
            MatchArm {
                pattern: Pattern {
                    kind: PatternKind::Ctor {
                        name: Ident {
                            name: format!("{{{}}}", h.text()),
                            span,
                        },
                        targs: None,
                        args: None,
                    },
                    span,
                },
                guard: None,
                body: Block {
                    stmts: Vec::new(),
                    span,
                },
                span,
            }
        }
    }
}

// ----- patterns --------------------------------------------------------------

pub fn pattern(n: &Node) -> Pattern {
    pattern_of(v::Pattern::of(n))
}

fn pattern_of(p: v::Pattern) -> Pattern {
    let span = p.span();
    let kind = match p {
        v::Pattern::PWild(_) => PatternKind::Wildcard,
        v::Pattern::PBind(b) => PatternKind::Binding(ident(b.name())),
        v::Pattern::PLit(l) => PatternKind::Literal(match l.value() {
            v::Literal::Int(x) => Literal::Int(x.text().parse().unwrap_or(0)),
            v::Literal::Float(x) => Literal::Float(x.text().parse().unwrap_or(0.0)),
            v::Literal::Str(x) => Literal::Str(x.text().to_string()),
            v::Literal::Bool(x) => Literal::Bool(x.text() == "True"),
        }),
        v::Pattern::PNone(_) => PatternKind::None,
        v::Pattern::PCtor(c) => PatternKind::Ctor {
            name: ident(c.name()),
            targs: c.targs().map(|ts| ts.items().map(ty_of).collect()),
            args: c.args().map(|args| {
                args.items()
                    .map(|a| PatArg {
                        name: a.name().map(ident),
                        pat: pattern_of(a.pattern()),
                        span: a.span(),
                    })
                    .collect()
            }),
        },
        v::Pattern::POr(o) => PatternKind::Or(o.alts().map(pattern_of).collect()),
        v::Pattern::PAs(a) => PatternKind::As {
            pat: Box::new(pattern_of(a.pattern())),
            name: ident(a.name()),
        },
        v::Pattern::PParen(x) => PatternKind::Paren(Box::new(pattern_of(x.inner()))),
        v::Pattern::PTuple(t) => PatternKind::Tuple(t.items().map(pattern_of).collect()),
        v::Pattern::PList(l) => PatternKind::List {
            items: l.items().items().map(pattern_of).collect(),
            rest: l.rest().map(|r| ListRest {
                name: r.name().map(ident),
                span: r.span(),
            }),
        },
        v::Pattern::PError(_) => PatternKind::Error,
    };
    Pattern { kind, span }
}

// ----- declarations ------------------------------------------------------------

fn doc(d: Option<v::Doc>) -> Option<DocString> {
    d.map(|d| DocString {
        text: d.text().to_string(),
        span: d.span(),
    })
}

fn field_of(f: v::Field) -> Field {
    Field {
        private: f.private().map(|p| p.span()),
        name: ident(f.name()),
        ty: ty_of(f.ty()),
        default: f.default().map(expr_of),
        doc: doc(f.doc()),
        span: f.span(),
    }
}

/// A member: `None` for an `absent` one.
pub fn member(n: &Node) -> Option<Member> {
    member_of(v::Member::of(n))
}

fn member_of(m: v::Member) -> Option<Member> {
    Some(match m {
        v::Member::Decl(d) => Member::Decl(decl(d.node())),
        v::Member::Hole(h) => Member::Decl(hole_decl(h)),
        v::Member::Field(f) => Member::Field(field_of(f)),
        v::Member::Const(c) => Member::Const(Const {
            name: ident(c.name()),
            value: expr_of(c.value()),
            span: c.span(),
        }),
    })
}

fn hole_decl(h: v::Hole) -> Decl {
    let span = h.span();
    let name = Ident {
        name: format!("{{{}}}", h.text()),
        span,
    };
    crate::pipeline::parser::Parser::empty_decl(DeclHead::Hole, span, name)
}

pub fn decl_head(k: Kind) -> Option<DeclHead> {
    Some(match k {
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
        Kind::Hole => DeclHead::Hole,
        _ => return None,
    })
}

/// A declaration node, or a hole standing for declarations.
pub fn decl(n: &Node) -> Decl {
    if n.kind == Kind::Hole {
        return hole_decl(v::Hole(n));
    }
    let head = decl_head(n.kind).expect("a declaration");
    let d = v::DeclParts(n);
    let span = n.span;
    Decl {
        head,
        head_span: kw(d.head(), span),
        name: ident(d.name()),
        doc: doc(d.doc()),
        type_params: d
            .tparams()
            .items()
            .map(|tp| TypeParam {
                name: ident(tp.name()),
                bound: tp.bound().map(ty_of),
                span: tp.span(),
            })
            .collect(),
        params: d.params().map(|ps| ps.items().map(param_of).collect()),
        ret: d.ret().map(ty_of),
        lends: d.lends().map(|l| l.span()),
        raises: d.raises().map(raises_of),
        relation: d.implements().and_then(|r| {
            let mut ts = r.targets().map(ty_of);
            let target = ts.next()?;
            let word = match r.kw() {
                Some(k) => Ident {
                    name: k.text().to_string(),
                    span: k.span(),
                },
                None => Ident {
                    name: "implements".into(),
                    span: r.span(),
                },
            };
            Some(Relation {
                word,
                target,
                more: ts.collect(),
                span: r.span(),
            })
        }),
        value: d.value().map(ty_of),
        init: d.init().map(expr_of),
        private: d.private().map(|p| p.span()),
        body: d.body().map(block_of),
        members: d.members().items().filter_map(member_of).collect(),
        variants: d
            .variants()
            .items()
            .map(|x| Variant {
                name: ident(x.name()),
                fields: x.fields().items().map(field_of).collect(),
                parens: x.parens().is_some(),
                broken: x.broken().is_some(),
                span: x.span(),
            })
            .collect(),
        header_error: d.broken().is_some(),
        form: d.form().map(|f| FormHead {
            word: ident(f.word()),
            path: ModPath {
                parts: f.path().map(ident).collect(),
                span: f.span(),
            },
        }),
        on: d.on().map(expr_of),
        derive: d.derive().map(ident),
        external: d.external().map(|x| x.span()),
        stub: d.stub().map(|x| x.span()),
        span,
    }
}
