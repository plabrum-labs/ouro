//! Reading the syntax tree: the views, and what the compiler derives from
//! a node's text (operators, literal values, format specs).

pub use ouro_rt::syntax::{view as v, Kind, Node, View};

use crate::constructs::operators::{BinOp, UnaryOp};
use crate::constructs::strings::FormatSpec;
use crate::driver::span::Span;

pub fn bin_op(b: v::Binary) -> BinOp {
    BinOp::of(b.op().text()).unwrap_or(BinOp::Add)
}

pub fn unary_op(u: v::Unary) -> UnaryOp {
    match u.op().text() {
        "not" => UnaryOp::Not,
        "~" => UnaryOp::Invert,
        _ => UnaryOp::Neg,
    }
}

pub fn int_value(i: v::Int) -> i64 {
    i.text().parse().unwrap_or(0)
}

pub fn float_value(f: v::Float) -> f64 {
    f.text().parse().unwrap_or(0.0)
}

pub fn bool_value(b: v::Bool) -> bool {
    b.text() == "True"
}

pub fn spec(s: Option<v::Spec>) -> Option<FormatSpec> {
    s.and_then(FormatSpec::of)
}

pub fn strip_parens(e: v::Expr) -> v::Expr {
    match e {
        v::Expr::Paren(p) => strip_parens(p.inner()),
        _ => e,
    }
}

/// The span of a declaration's keyword, or of the declaration when a macro
/// made it without one.
pub fn head_span(d: v::DeclParts) -> Span {
    d.head().map_or(d.span(), |k| k.span())
}

/// `implements A, B`, when it names at least one contract.
pub fn relation(d: v::DeclParts) -> Option<v::Implements> {
    d.implements().filter(|i| i.targets().len() > 0)
}

/// The contracts after `implements`.
pub fn implemented(d: v::DeclParts) -> impl Iterator<Item = v::TypeExpr> {
    relation(d).into_iter().flat_map(|i| i.targets())
}

/// The parameters of a declaration that has a list.
pub fn params(d: v::DeclParts) -> Option<Vec<v::ParamItem>> {
    if d.kind() == Kind::Hole {
        return None;
    }
    d.params().map(|ps| ps.items().collect())
}

/// A keyword's span, or `fallback` when a macro made the node without one.
pub fn kw_span(k: Option<v::Keyword>, fallback: Span) -> Span {
    k.map_or(fallback, |k| k.span())
}

/// The `case` arms of a `match`; a hole only stands in a quote.
pub fn cases(m: v::Match) -> Vec<v::Case> {
    m.arms()
        .filter_map(|a| match a {
            v::Arm::Case(c) => Some(c),
            v::Arm::Hole(_) => None,
        })
        .collect()
}

/// The name a type names: `list` of `list[int]`.
pub fn type_name<'a>(t: v::TypeExpr<'a>) -> Option<&'a str> {
    match t {
        v::TypeExpr::TName(n) => Some(n.name().text()),
        _ => None,
    }
}

/// Whether `t` is the name `name` without type arguments.
pub fn is_bare(t: v::TypeExpr, name: &str) -> bool {
    matches!(t, v::TypeExpr::TName(n) if n.name().text() == name && n.args().len() == 0)
}

/// The name a member declares; `None` for a hole.
pub fn member_name(m: v::Member) -> Option<v::Name> {
    match m {
        v::Member::Decl(d) => Some(d.parts().name()),
        v::Member::Field(f) => Some(f.name()),
        v::Member::Const(c) => Some(c.name()),
        v::Member::Hole(_) => None,
    }
}

/// The expressions directly inside `e`, in evaluation order: a
/// comprehension's clauses before its element, a lambda's body, a quote's
/// holes.
pub fn subexprs(e: v::Expr) -> Vec<v::Expr> {
    match e {
        v::Expr::Call(c) => std::iter::once(c.func())
            .chain(c.args().map(|a| a.value()))
            .collect(),
        v::Expr::Attr(a) => vec![a.base()],
        v::Expr::Paren(p) => vec![p.inner()],
        v::Expr::Spread(s) => vec![s.inner()],
        v::Expr::Unary(u) => vec![u.operand()],
        v::Expr::Index(i) => vec![i.base(), i.index()],
        v::Expr::Binary(b) => vec![b.lhs(), b.rhs()],
        v::Expr::Slice(s) => std::iter::once(s.base())
            .chain(s.lo())
            .chain(s.hi())
            .collect(),
        v::Expr::Cond(c) => vec![c.then(), c.cond(), c.otherwise()],
        v::Expr::Fstr(f) => f
            .parts()
            .filter_map(|p| match p {
                v::FstrPart::FstrExpr(x) => Some(x.expr()),
                v::FstrPart::FstrLit(_) => None,
            })
            .collect(),
        v::Expr::List(l) => l.items().collect(),
        v::Expr::Tuple(t) => t.items().collect(),
        v::Expr::Dict(d) => d.items().collect(),
        v::Expr::Comp(c) => clause_exprs(c.clauses()).chain([c.elem()]).collect(),
        v::Expr::DictComp(c) => clause_exprs(c.clauses()).chain([c.elem()]).collect(),
        v::Expr::Lambda(l) => vec![l.body()],
        v::Expr::Quote(q) => q.holes().map(|h| h.expr()).collect(),
        v::Expr::Int(_)
        | v::Expr::Float(_)
        | v::Expr::Str(_)
        | v::Expr::Bool(_)
        | v::Expr::NoneLit(_)
        | v::Expr::Name(_)
        | v::Expr::Hole(_)
        | v::Expr::ErrorExpr(_) => Vec::new(),
    }
}

fn clause_exprs<'a>(cs: impl Iterator<Item = v::Clause<'a>>) -> impl Iterator<Item = v::Expr<'a>> {
    cs.map(|c| match c {
        v::Clause::CompFor(f) => f.iter(),
        v::Clause::CompIf(i) => i.cond(),
    })
}

/// The keyword a declaration of kind `k` is written with.
pub fn head_word(k: Kind) -> &'static str {
    match k {
        Kind::Def => "def",
        Kind::Record => "record",
        Kind::Property => "property",
        Kind::Type => "type",
        Kind::Value => "value",
        Kind::Enum => "enum",
        Kind::Contract => "contract",
        Kind::Module => "module",
        Kind::Posting => "posting",
        Kind::Macro => "macro",
        Kind::Impl => "implements",
        Kind::Use => "form",
        _ => "hole",
    }
}

/// The hole a name in a quote stands for: `{2}` is hole 2.
pub fn ident_hole(name: &str) -> Option<usize> {
    name.strip_prefix('{')?.strip_suffix('}')?.parse().ok()
}
