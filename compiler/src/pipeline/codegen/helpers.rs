use super::*;

/// One `for` of a comprehension and the `if`s after it.
pub(crate) struct CompGroup<'a> {
    pub(crate) target: &'a CompTarget,
    pub(crate) iter: &'a Expr,
    pub(crate) filters: Vec<&'a Expr>,
}

/// Whether `e` contains a call that can raise.
pub(crate) fn expr_raises(e: &Expr, typed: &Typed) -> bool {
    let go = |x: &Expr| expr_raises(x, typed);
    match &e.kind {
        ExprKind::Call { func, args } => {
            typed.raising_calls.contains_key(&e.span)
                || go(func)
                || args.iter().any(|a| go(&a.value))
        }
        ExprKind::Field { base, .. } | ExprKind::Paren(base) | ExprKind::Spread(base) => go(base),
        ExprKind::Unary { operand, .. } => go(operand),
        ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
            go(a) || go(b)
        }
        ExprKind::Slice { base, lo, hi } => go(base) || lo.iter().chain(hi).any(|x| go(x)),
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => go(then) || go(cond) || go(otherwise),
        ExprKind::FStr(parts) => parts.iter().any(|p| match p {
            FStrPart::Expr(x, _) => go(x),
            FStrPart::Lit { .. } => false,
        }),
        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Dict(items) => {
            items.iter().any(go)
        }
        ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
            go(elem)
                || clauses.iter().any(|c| match c {
                    CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => go(x),
                })
        }
        // Creating a closure can't fail; its body's failing calls return
        // from the closure.
        ExprKind::Lambda(_) => false,
        ExprKind::Quote(q) => q.holes.iter().any(|h| go(&h.expr)),
        ExprKind::Hole(_) => false,
        ExprKind::Name(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Error => false,
    }
}

/// Whether `e` (a lambda body) uses `Self` in a default hook, which is the
/// reference `this` a closure must own.
pub(crate) fn uses_self(e: &Expr, typed: &Typed) -> bool {
    let mut found = false;
    walk(e, &mut |x| {
        if matches!(x.kind, ExprKind::Name(_))
            && matches!(typed.res.uses.get(&x.span), Some(Res::Type(id)) if typed.contract(*id).is_some())
        {
            found = true;
        }
    });
    found
}

/// Call `f` on `e` and every expression inside it, lambda bodies included.
pub(super) fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Call { func, args } => {
            walk(func, f);
            for a in args {
                walk(&a.value, f);
            }
        }
        ExprKind::Field { base, .. } | ExprKind::Paren(base) | ExprKind::Spread(base) => {
            walk(base, f)
        }
        ExprKind::Unary { operand, .. } => walk(operand, f),
        ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
            walk(a, f);
            walk(b, f);
        }
        ExprKind::Slice { base, lo, hi } => {
            walk(base, f);
            for x in lo.iter().chain(hi) {
                walk(x, f);
            }
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => {
            walk(then, f);
            walk(cond, f);
            walk(otherwise, f);
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(x, _) = p {
                    walk(x, f);
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Dict(items) => {
            for i in items {
                walk(i, f);
            }
        }
        ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
            for c in clauses {
                match c {
                    CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => walk(x, f),
                }
            }
            walk(elem, f);
        }
        ExprKind::Lambda(l) => walk(&l.body, f),
        ExprKind::Quote(q) => q.holes.iter().for_each(|h| walk(&h.expr, f)),
        ExprKind::Hole(_) => {}
        ExprKind::Name(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Error => {}
    }
}

/// Every local used in `e`, in order (with repeats).
pub(super) fn local_uses(e: &Expr, typed: &Typed, out: &mut Vec<LocalId>) {
    let mut go = |x: &Expr| local_uses(x, typed, out);
    match &e.kind {
        ExprKind::Name(_) => {
            if let Some(Res::Local(id)) = typed.res.uses.get(&e.span) {
                out.push(*id);
            }
        }
        ExprKind::Call { func, args } => {
            go(func);
            for a in args {
                go(&a.value);
            }
        }
        ExprKind::Field { base, .. } | ExprKind::Paren(base) | ExprKind::Spread(base) => go(base),
        ExprKind::Unary { operand, .. } => go(operand),
        ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
            go(a);
            go(b);
        }
        ExprKind::Slice { base, lo, hi } => {
            go(base);
            for x in lo.iter().chain(hi) {
                go(x);
            }
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => {
            go(then);
            go(cond);
            go(otherwise);
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(x, _) = p {
                    go(x);
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Dict(items) => {
            items.iter().for_each(go)
        }
        ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
            for c in clauses {
                match c {
                    CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => go(x),
                }
            }
            go(elem);
        }
        ExprKind::Lambda(l) => go(&l.body),
        ExprKind::Quote(q) => q.holes.iter().for_each(|h| go(&h.expr)),
        ExprKind::Hole(_) => {}
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Error => {}
    }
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
pub(crate) fn arg_order(params: &[&str], args: &[Arg]) -> Vec<usize> {
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            args.iter()
                .position(|a| a.name.as_ref().is_some_and(|n| n.name == *p))
                .unwrap_or(i)
        })
        .collect()
}

pub(crate) fn strip_parens(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Paren(inner) => strip_parens(inner),
        _ => e,
    }
}

pub(crate) fn is_self_call<'e>(e: &'e Expr, func: FuncId, typed: &Typed) -> Option<&'e [Arg]> {
    let ExprKind::Call { func: callee, args } = &e.kind else {
        return None;
    };
    match typed.res.uses.get(&callee.span) {
        Some(Res::Func(id)) if *id == func => Some(args),
        _ => None,
    }
}

/// Whether `e`, in `return` position, has a self call in tail position:
/// `e` itself, or (recursively) an arm of a conditional expression.
pub(crate) fn expr_has_tail_call(e: &Expr, func: FuncId, typed: &Typed) -> bool {
    let e = strip_parens(e);
    if is_self_call(e, func, typed).is_some() {
        return true;
    }
    match &e.kind {
        ExprKind::Cond {
            then, otherwise, ..
        } => expr_has_tail_call(then, func, typed) || expr_has_tail_call(otherwise, func, typed),
        _ => false,
    }
}

pub(crate) fn block_has_tail_call(block: &Block, func: FuncId, typed: &Typed) -> bool {
    block.stmts.iter().any(|s| match &s.kind {
        StmtKind::Return(Some(e)) => expr_has_tail_call(e, func, typed),
        StmtKind::If {
            branches,
            else_body,
        } => {
            branches
                .iter()
                .any(|b| block_has_tail_call(&b.body, func, typed))
                || else_body
                    .as_ref()
                    .is_some_and(|b| block_has_tail_call(b, func, typed))
        }
        StmtKind::Match { arms, .. } => arms
            .iter()
            .any(|a| block_has_tail_call(&a.body, func, typed)),
        _ => false,
    })
}

/// Whether the pattern binds any name.
pub(crate) fn has_binds(tp: &TPat) -> bool {
    match &tp.kind {
        TPatKind::Bind(_) | TPatKind::As(..) => true,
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
        TPatKind::Wild | TPatKind::Bind(_) => vec![tp.clone()],
    }
}
