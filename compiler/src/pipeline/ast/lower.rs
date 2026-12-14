//! AST → syntax tree, keeping every span. [`super::lift`] is the inverse.

use ouro_rt::syntax::view as v;
use ouro_rt::syntax::{Kind, Node};

use super::*;

fn leaf(kind: Kind, text: &str, span: Span) -> Node {
    Node::leaf(kind, text, span)
}

pub fn name(i: &Ident) -> Node {
    leaf(Kind::Name, &i.name, i.span)
}

fn flag(kind: Kind, span: Option<Span>) -> Option<Node> {
    span.map(|s| leaf(kind, "", s))
}

fn keyword(word: &str, span: Span) -> Option<Node> {
    Some(leaf(Kind::Keyword, word, span))
}

fn hole(i: usize, span: Span) -> Node {
    leaf(Kind::Hole, &i.to_string(), span)
}

pub fn expr(e: &Expr) -> Node {
    let s = e.span;
    match &e.kind {
        ExprKind::Int(n) => leaf(Kind::Int, &n.to_string(), s),
        ExprKind::Float(x) => leaf(Kind::Float, &format!("{x:?}"), s),
        ExprKind::Str(t) => leaf(Kind::Str, t, s),
        ExprKind::Bool(b) => leaf(Kind::Bool, if *b { "True" } else { "False" }, s),
        ExprKind::None => leaf(Kind::NoneLit, "", s),
        ExprKind::Name(n) => leaf(Kind::Name, n, s),
        ExprKind::FStr(parts) => v::Fstr::new(
            s,
            parts
                .iter()
                .map(|p| match p {
                    FStrPart::Lit { value, span } => leaf(Kind::FstrLit, value, *span),
                    FStrPart::Expr(x, spec) => {
                        v::FstrExpr::new(x.span, expr(x), spec.as_ref().map(format_spec))
                    }
                })
                .collect(),
        ),
        ExprKind::Call { func, args } => {
            v::Call::new(s, expr(func), args.iter().map(arg).collect())
        }
        ExprKind::Field { base, name: n } => v::Attr::new(s, expr(base), name(n)),
        ExprKind::Index { base, index } => v::Index::new(s, expr(base), expr(index)),
        ExprKind::Slice { base, lo, hi } => v::Slice::new(
            s,
            expr(base),
            lo.as_deref().map(expr),
            hi.as_deref().map(expr),
        ),
        ExprKind::Paren(x) => v::Paren::new(s, expr(x)),
        ExprKind::Unary {
            op,
            op_span,
            operand,
        } => {
            let op = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "not",
                UnaryOp::Invert => "~",
            };
            v::Unary::new(s, leaf(Kind::Op, op, *op_span), expr(operand))
        }
        ExprKind::Binary {
            op,
            op_span,
            lhs,
            rhs,
        } => v::Binary::new(
            s,
            expr(lhs),
            leaf(Kind::Op, op.as_str(), *op_span),
            expr(rhs),
        ),
        ExprKind::List(items) => v::List::new(s, items.iter().map(expr).collect()),
        ExprKind::Spread(x) => v::Spread::new(s, expr(x)),
        ExprKind::Tuple(items) => v::Tuple::new(s, items.iter().map(expr).collect()),
        ExprKind::Dict(items) => v::Dict::new(s, items.iter().map(expr).collect()),
        ExprKind::Comprehension { elem, clauses } => {
            v::Comp::new(s, expr(elem), clauses.iter().map(clause).collect())
        }
        ExprKind::DictComp { elem, clauses } => {
            v::DictComp::new(s, expr(elem), clauses.iter().map(clause).collect())
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => v::Cond::new(s, expr(then), expr(cond), expr(otherwise)),
        ExprKind::Lambda(l) => v::Lambda::new(
            s,
            keyword("fn", l.fn_span),
            v::Params::new(s, l.params.iter().map(param).collect()),
            l.ret.as_ref().map(ty),
            expr(&l.body),
        ),
        ExprKind::Quote(q) => v::Quote::new(
            s,
            keyword("quote", q.kw_span),
            quote_body(&q.body, s),
            q.holes
                .iter()
                .map(|h| {
                    v::QuoteHole::new(
                        h.span,
                        h.splice.then(|| leaf(Kind::Splice, "", h.span)),
                        expr(&h.expr),
                    )
                })
                .collect(),
        ),
        ExprKind::Hole(i) => hole(*i, s),
        ExprKind::Error => leaf(Kind::ErrorExpr, "", s),
    }
}

fn quote_body(b: &QuoteBody, span: Span) -> Node {
    match b {
        QuoteBody::Expr(e) => expr(e),
        QuoteBody::Arg(a) => arg(a),
        QuoteBody::Arm(a) => arm(a),
        QuoteBody::Stmts(stmts) => v::Stmts::new(span, stmts.iter().map(stmt).collect()),
        QuoteBody::Decls(items) => v::Decls::new(span, items.iter().map(member).collect()),
    }
}

pub fn format_spec(f: &FormatSpec) -> Node {
    let align = match f.align {
        Some(Align::Left) => "<",
        Some(Align::Right) => ">",
        None => "",
    };
    let text = format!(
        "{align};{};{};{};{}",
        u8::from(f.zero),
        f.width.map_or(String::new(), |w| w.to_string()),
        u8::from(f.grouping),
        f.precision.map_or(String::new(), |p| p.to_string())
    );
    leaf(Kind::Spec, &text, f.span)
}

pub fn arg(a: &Arg) -> Node {
    v::Arg::new(a.span, a.name.as_ref().map(name), expr(&a.value))
}

fn clause(c: &CompClause) -> Node {
    match c {
        CompClause::For {
            target: t,
            iter,
            span,
        } => v::CompFor::new(*span, target(t), expr(iter)),
        CompClause::If { cond, span } => v::CompIf::new(*span, expr(cond)),
    }
}

pub fn target(t: &BindTarget) -> Node {
    match t {
        BindTarget::Name(n) => name(n),
        BindTarget::Discard(s) => leaf(Kind::Discard, "", *s),
        BindTarget::Tuple(items, s) => v::Targets::new(*s, items.iter().map(target).collect()),
    }
}

pub fn param(p: &Param) -> Node {
    if let (Some(i), None, None) = (ident_hole(&p.name.name), &p.ty, &p.default) {
        return hole(i, p.span);
    }
    v::Param::new(
        p.span,
        name(&p.name),
        p.ty.as_ref().map(ty),
        p.default.as_ref().map(expr),
    )
}

// ----- types -----------------------------------------------------------------

pub fn ty(t: &TypeExpr) -> Node {
    let s = t.span;
    match &t.kind {
        TypeExprKind::Name { name: n, args } => {
            v::TName::new(s, name(n), args.iter().map(ty).collect())
        }
        TypeExprKind::None => leaf(Kind::TNone, "", s),
        TypeExprKind::Union(ts) => v::TUnion::new(s, ts.iter().map(ty).collect()),
        TypeExprKind::Fn {
            params,
            ret,
            lends,
            raises: r,
        } => v::TFn::new(
            s,
            v::Types::new(s, params.iter().map(ty).collect()),
            ty(ret),
            flag(Kind::Lends, *lends),
            r.as_ref().map(raises),
        ),
        TypeExprKind::Paren(x) => v::TParen::new(s, ty(x)),
        TypeExprKind::Param {
            name: n,
            ty: t,
            default,
        } => v::TParam::new(s, name(n), ty(t), flag(Kind::HasDefault, *default)),
        TypeExprKind::Hole(i) => leaf(Kind::THole, &i.to_string(), s),
        TypeExprKind::Error => leaf(Kind::TError, "", s),
    }
}

fn raises(r: &Raises) -> Node {
    v::Raises::new(r.span, r.types.iter().map(ty).collect())
}

// ----- statements ------------------------------------------------------------

pub fn block(b: &Block) -> Node {
    v::Block::new(b.span, b.stmts.iter().map(stmt).collect())
}

pub fn stmt(st: &Stmt) -> Node {
    let s = st.span;
    match &st.kind {
        StmtKind::Let {
            target: t,
            ty: annot,
            value,
            except,
        } => v::Let::new(
            s,
            target(t),
            annot.as_ref().map(ty),
            expr(value),
            except
                .as_ref()
                .map(|x| v::Except::new(x.span, x.binding.as_ref().map(name), block(&x.block))),
        ),
        StmtKind::Return(e) => v::Return::new(s, e.as_ref().map(expr)),
        StmtKind::If {
            branches,
            else_body,
        } => v::If::new(
            s,
            branches
                .iter()
                .map(|b| v::Branch::new(b.span, expr(&b.cond), block(&b.body)))
                .collect(),
            else_body.as_ref().map(block),
        ),
        StmtKind::Pass => leaf(Kind::Pass, "", s),
        StmtKind::Expr(e) => v::ExprStmt::new(s, expr(e)),
        StmtKind::Raise(e) => v::Raise::new(s, e.as_ref().map(expr)),
        StmtKind::Try {
            body,
            arms,
            try_span,
        } => v::Try::new(
            s,
            keyword("try", *try_span),
            block(body),
            arms.iter()
                .map(|a| {
                    v::ExceptArm::new(
                        a.span,
                        a.pattern.as_ref().map(pattern),
                        a.guard.as_ref().map(expr),
                        block(&a.body),
                    )
                })
                .collect(),
        ),
        StmtKind::Match { scrutinee, arms } => {
            v::Match::new(s, expr(scrutinee), arms.iter().map(arm).collect())
        }
        StmtKind::Yield {
            target: t,
            value,
            yield_span,
        } => v::Yield::new(
            s,
            keyword("yield", *yield_span),
            t.as_ref().map(target),
            expr(value),
        ),
        StmtKind::With {
            call,
            name: t,
            body,
            with_span,
        } => v::With::new(
            s,
            keyword("with", *with_span),
            expr(call),
            target(t),
            block(body),
        ),
        StmtKind::Error => leaf(Kind::StmtError, "", s),
    }
}

pub fn arm(a: &MatchArm) -> Node {
    if let Some(i) = a.hole() {
        return hole(i, a.span);
    }
    v::Case::new(
        a.span,
        pattern(&a.pattern),
        a.guard.as_ref().map(expr),
        block(&a.body),
    )
}

// ----- patterns --------------------------------------------------------------

pub fn pattern(p: &Pattern) -> Node {
    let s = p.span;
    match &p.kind {
        PatternKind::Wildcard => leaf(Kind::PWild, "", s),
        PatternKind::Binding(n) => v::PBind::new(s, name(n)),
        PatternKind::Literal(l) => {
            let lit = match l {
                Literal::Int(n) => leaf(Kind::Int, &n.to_string(), s),
                Literal::Float(x) => leaf(Kind::Float, &format!("{x:?}"), s),
                Literal::Str(t) => leaf(Kind::Str, t, s),
                Literal::Bool(b) => leaf(Kind::Bool, if *b { "True" } else { "False" }, s),
            };
            v::PLit::new(s, lit)
        }
        PatternKind::None => leaf(Kind::PNone, "", s),
        PatternKind::Ctor {
            name: n,
            targs,
            args,
        } => v::PCtor::new(
            s,
            name(n),
            targs
                .as_ref()
                .map(|ts| v::Types::new(s, ts.iter().map(ty).collect())),
            args.as_ref().map(|args| {
                v::Pargs::new(
                    s,
                    args.iter()
                        .map(|a| v::Parg::new(a.span, a.name.as_ref().map(name), pattern(&a.pat)))
                        .collect(),
                )
            }),
        ),
        PatternKind::Or(ps) => v::POr::new(s, ps.iter().map(pattern).collect()),
        PatternKind::As { pat, name: n } => v::PAs::new(s, pattern(pat), name(n)),
        PatternKind::Paren(x) => v::PParen::new(s, pattern(x)),
        PatternKind::Tuple(ps) => v::PTuple::new(s, ps.iter().map(pattern).collect()),
        PatternKind::List { items, rest } => v::PList::new(
            s,
            v::Patterns::new(s, items.iter().map(pattern).collect()),
            rest.as_ref()
                .map(|r| v::Rest::new(r.span, r.name.as_ref().map(name))),
        ),
        PatternKind::Error => leaf(Kind::PError, "", s),
    }
}

// ----- declarations ------------------------------------------------------------

fn doc(d: &Option<DocString>) -> Option<Node> {
    d.as_ref().map(|d| leaf(Kind::Doc, &d.text, d.span))
}

pub fn field(f: &Field) -> Node {
    v::Field::new(
        f.span,
        flag(Kind::Private, f.private),
        name(&f.name),
        ty(&f.ty),
        f.default.as_ref().map(expr),
        doc(&f.doc),
    )
}

pub fn member(m: &Member) -> Node {
    match m {
        Member::Field(f) => field(f),
        Member::Decl(d) => decl(d),
        Member::Const(c) => v::Const::new(c.span, name(&c.name), expr(&c.value)),
    }
}

pub fn decl_kind(head: DeclHead) -> Kind {
    match head {
        DeclHead::Def => Kind::Def,
        DeclHead::Record => Kind::Record,
        DeclHead::Property => Kind::Property,
        DeclHead::Type => Kind::Type,
        DeclHead::Value => Kind::Value,
        DeclHead::Enum => Kind::Enum,
        DeclHead::Contract => Kind::Contract,
        DeclHead::Module => Kind::Module,
        DeclHead::Posting => Kind::Posting,
        DeclHead::Form => Kind::Use,
        DeclHead::Macro => Kind::Macro,
        DeclHead::Impl => Kind::Impl,
        DeclHead::Hole => Kind::Hole,
    }
}

pub fn decl(d: &Decl) -> Node {
    let s = d.span;
    if d.head == DeclHead::Hole {
        return hole(ident_hole(&d.name.name).unwrap_or(0), s);
    }
    let tparams = d
        .type_params
        .iter()
        .map(|tp| v::Tparam::new(tp.span, name(&tp.name), tp.bound.as_ref().map(ty)))
        .collect();
    let variants = d
        .variants
        .iter()
        .map(|x| {
            v::Variant::new(
                x.span,
                name(&x.name),
                v::Fields::new(x.span, x.fields.iter().map(field).collect()),
                x.parens.then(|| leaf(Kind::Parens, "", x.span)),
                x.broken.then(|| leaf(Kind::Broken, "", x.span)),
            )
        })
        .collect();
    v::new_decl(
        decl_kind(d.head),
        s,
        keyword(decl_kind(d.head).name(), d.head_span),
        name(&d.name),
        doc(&d.doc),
        v::Tparams::new(s, tparams),
        d.params
            .as_ref()
            .map(|ps| v::Params::new(s, ps.iter().map(param).collect())),
        d.ret.as_ref().map(ty),
        flag(Kind::Lends, d.lends),
        d.raises.as_ref().map(raises),
        d.relation.as_ref().map(|r| {
            v::Implements::new(
                r.span,
                keyword(&r.word.name, r.word.span),
                r.targets().map(ty).collect(),
            )
        }),
        d.value.as_ref().map(ty),
        d.init.as_ref().map(expr),
        flag(Kind::Private, d.private),
        d.body.as_ref().map(block),
        v::Members::new(s, d.members.iter().map(member).collect()),
        v::Variants::new(s, variants),
        d.header_error.then(|| leaf(Kind::Broken, "", s)),
        d.form.as_ref().map(|f| {
            v::FormHead::new(
                f.path.span,
                name(&f.word),
                f.path.parts.iter().map(name).collect(),
            )
        }),
        d.on.as_ref().map(expr),
        v::Args::new(s, Vec::new()),
        None,
        d.derive.as_ref().map(name),
        flag(Kind::Extern, d.external),
        flag(Kind::Stub, d.stub),
    )
}
