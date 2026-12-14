//! Reading the syntax tree: the views, and what the compiler derives from
//! a node's text (operators, literal values, format specs).

pub use ouro_rt::syntax::{view as v, Kind, Node, View};

use crate::driver::span::Span;
use crate::pipeline::ast::{lift, BinOp, FormatSpec, UnaryOp};

pub fn bin_op(b: v::Binary) -> BinOp {
    lift::binop(b.op().text()).unwrap_or(BinOp::Add)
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
    s.and_then(lift::format_spec)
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
