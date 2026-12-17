use super::*;
pub(crate) use crate::pipeline::tree::strip_parens;
use crate::pipeline::tree::{cases, subexprs};

/// One `for` of a comprehension and the `if`s after it.
pub(crate) struct CompGroup<'a> {
    pub(crate) target: v::Target<'a>,
    pub(crate) iter: v::Expr<'a>,
    pub(crate) filters: Vec<v::Expr<'a>>,
}

/// Whether `e` contains a call that can raise.
pub(crate) fn expr_raises(e: v::Expr, typed: &Typed) -> bool {
    match e {
        // Creating a closure can't fail; its body's failing calls return
        // from the closure.
        v::Expr::Lambda(_) => false,
        v::Expr::Call(_) if typed.raising_calls.contains_key(&e.span()) => true,
        _ => subexprs(e).into_iter().any(|x| expr_raises(x, typed)),
    }
}

/// Whether `e` (a lambda body) uses `Self` in a default hook, which is the
/// reference `this` a closure must own.
pub(crate) fn uses_self(e: v::Expr, typed: &Typed) -> bool {
    let mut found = false;
    walk(e, &mut |x| {
        if matches!(x, v::Expr::Name(_))
            && matches!(typed.res.uses.get(&x.span()), Some(Res::Type(id)) if typed.contract(*id).is_some())
        {
            found = true;
        }
    });
    found
}

/// Call `f` on `e` and every expression inside it, lambda bodies included.
pub(super) fn walk(e: v::Expr, f: &mut dyn FnMut(v::Expr)) {
    f(e);
    for x in subexprs(e) {
        walk(x, f);
    }
}

/// Every local used in `e`, in order (with repeats).
pub(super) fn local_uses(e: v::Expr, typed: &Typed, out: &mut Vec<LocalId>) {
    walk(e, &mut |x| {
        if let (v::Expr::Name(_), Some(Res::Local(id))) = (x, typed.res.uses.get(&x.span())) {
            out.push(*id);
        }
    });
}

/// Wrap `raw` (of type `from`) into the wider type `to`: into `T | None`,
/// and through lists, tuples and optionals of those (covariance).
pub(super) fn coerce(raw: String, from: &Type, to: &Type) -> String {
    if from == to {
        return raw;
    }
    match (from, to) {
        (Type::None, Type::Optional(_)) => {
            format!("{{ let _: () = {raw}; ::std::option::Option::None }}")
        }
        (Type::Optional(a), Type::Optional(b)) => format!(
            "::std::option::Option::map({raw}, |__c| {})",
            coerce("__c".into(), a, b)
        ),
        // In generic code `T` may be optional itself: keep `T | None` flat.
        (Type::Param(..), Type::Optional(b)) if from == &**b => {
            format!("::ouro_rt::Nullable::canon(::std::option::Option::Some({raw}))")
        }
        (_, Type::Optional(b)) => {
            format!("::std::option::Option::Some({})", coerce(raw, from, b))
        }
        (Type::Union(a), Type::Union(b)) => {
            let (from_n, to_n) = (a.len(), b.len());
            let arms: Vec<String> = a
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let j = b
                        .iter()
                        .position(|t| t == m)
                        .expect("a member of the wider union");
                    format!("::ouro_rt::U{from_n}::M{i}(__m) => ::ouro_rt::U{to_n}::M{j}(__m)")
                })
                .collect();
            format!("match {raw} {{ {} }}", arms.join(", "))
        }
        (_, Type::Union(b)) => {
            let j = b
                .iter()
                .position(|t| t == from)
                .expect("a member of the union");
            format!("::ouro_rt::U{}::M{j}({raw})", b.len())
        }
        (Type::List(a), Type::List(b)) => format!(
            "::ouro_rt::List::map(&{raw}, |__c| {})",
            coerce("__c".into(), a, b)
        ),
        (Type::Tuple(a), Type::Tuple(b)) => {
            let parts: Vec<String> = a
                .iter()
                .zip(b)
                .enumerate()
                .map(|(i, (a, b))| coerce(format!("__c.{i}"), a, b))
                .collect();
            format!("{{ let __c = {raw}; ({},) }}", parts.join(", "))
        }
        _ => raw,
    }
}

/// For each parameter, the index of the argument that fills it. The
/// checker has already matched arguments to parameters by Python's rules.
pub(crate) fn arg_order(params: &[&str], args: &[v::Arg]) -> Vec<usize> {
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            args.iter()
                .position(|a| a.name().as_ref().is_some_and(|n| n.text() == *p))
                .unwrap_or(i)
        })
        .collect()
}

pub(crate) fn is_self_call<'e>(
    e: v::Expr<'e>,
    func: FuncId,
    typed: &Typed,
) -> Option<Vec<v::Arg<'e>>> {
    let v::Expr::Call(c) = e else {
        return None;
    };
    match typed.res.uses.get(&c.func().span()) {
        Some(Res::Func(id)) if *id == func => Some(c.args().collect()),
        _ => None,
    }
}

/// Whether `e`, in `return` position, has a self call in tail position:
/// `e` itself, or (recursively) an arm of a conditional expression.
pub(crate) fn expr_has_tail_call(e: v::Expr, func: FuncId, typed: &Typed) -> bool {
    let e = strip_parens(e);
    if is_self_call(e, func, typed).is_some() {
        return true;
    }
    match e {
        v::Expr::Cond(c) => {
            expr_has_tail_call(c.then(), func, typed)
                || expr_has_tail_call(c.otherwise(), func, typed)
        }
        _ => false,
    }
}

pub(crate) fn block_has_tail_call(block: v::Block, func: FuncId, typed: &Typed) -> bool {
    block.stmts().any(|s| match s {
        v::Stmt::Return(r) => r
            .value()
            .is_some_and(|e| expr_has_tail_call(e, func, typed)),
        v::Stmt::If(i) => {
            i.branches()
                .any(|b| block_has_tail_call(b.body(), func, typed))
                || i.else_body()
                    .is_some_and(|b| block_has_tail_call(b, func, typed))
        }
        v::Stmt::Match(m) => cases(m)
            .iter()
            .any(|a| block_has_tail_call(a.body(), func, typed)),
        _ => false,
    })
}

/// Whether the pattern binds any name.
pub(crate) fn has_binds(tp: &TPat) -> bool {
    match &tp.kind {
        TPatKind::Bind(_) | TPatKind::As(..) | TPatKind::Rest(_) => true,
        TPatKind::Wild => false,
        TPatKind::Ctor(_, subs) | TPatKind::Or(subs) => subs.iter().any(has_binds),
    }
}

/// The pattern as a list of alternatives with no or-pattern inside.
pub(crate) fn expand_or(tp: &TPat) -> Vec<TPat> {
    match &tp.kind {
        TPatKind::Or(alts) => alts.iter().flat_map(expand_or).collect(),
        TPatKind::As(inner, id) => expand_or(inner)
            .into_iter()
            .map(|p| TPat {
                kind: TPatKind::As(Box::new(p), *id),
                ty: tp.ty.clone(),
            })
            .collect(),
        TPatKind::Ctor(c, subs) => {
            let mut out: Vec<Vec<TPat>> = vec![Vec::new()];
            for sub in subs {
                let options = expand_or(sub);
                out = out
                    .into_iter()
                    .flat_map(|prefix| {
                        options.iter().map(move |o| {
                            let mut p = prefix.clone();
                            p.push(o.clone());
                            p
                        })
                    })
                    .collect();
            }
            out.into_iter()
                .map(|subs| TPat {
                    kind: TPatKind::Ctor(c.clone(), subs),
                    ty: tp.ty.clone(),
                })
                .collect()
        }
        TPatKind::Wild | TPatKind::Bind(_) | TPatKind::Rest(_) => vec![tp.clone()],
    }
}
