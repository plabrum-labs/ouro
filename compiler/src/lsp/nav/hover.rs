//! Hover text: types, signatures and generic instantiations.

use super::*;

/// `A | B`: the names of error types.
pub(super) fn error_names(_a: &Analysis, raises: &[Type]) -> String {
    let names: Vec<String> = raises.iter().map(|t| t.to_string()).collect();
    names.join(" | ")
}

/// A type annotation as written (without its layout).
pub(super) fn type_text(t: &TypeExpr) -> String {
    match &t.kind {
        TypeExprKind::Name { name, args } if args.is_empty() => name.name.clone(),
        TypeExprKind::Name { name, args } => {
            let args: Vec<String> = args.iter().map(type_text).collect();
            format!("{}[{}]", name.name, args.join(", "))
        }
        TypeExprKind::None => "None".into(),
        TypeExprKind::Union(parts) => parts.iter().map(type_text).collect::<Vec<_>>().join(" | "),
        TypeExprKind::Fn {
            params,
            ret,
            lends,
            raises,
        } => {
            let params: Vec<String> = params.iter().map(type_text).collect();
            let mut out = format!("fn({}) -> {}", params.join(", "), type_text(ret));
            if lends.is_some() {
                out += " lends";
            }
            if let Some(r) = raises {
                let types: Vec<String> = r.types.iter().map(type_text).collect();
                out += &format!(" raises {}", types.join(" | "));
            }
            out
        }
        TypeExprKind::Param { name, ty, default } => format!(
            "{}: {}{}",
            name.name,
            type_text(ty),
            if default.is_some() { " = ..." } else { "" }
        ),
        TypeExprKind::Paren(inner) => format!("({})", type_text(inner)),
        TypeExprKind::Hole(_) => "{...}".into(),
        TypeExprKind::Error => "...".into(),
    }
}

/// `name: T`, or nothing when the type is unknown.
pub(super) fn binding(name: &str, ty: &Type) -> Option<String> {
    (!ty.is_error()).then(|| format!("{name}: {ty}"))
}

/// `def f(a: int, b: str) -> bool`, `property total(self) -> int`, or
/// nothing when the header had a syntax error.
///
/// A generic function shows its type parameters at its declaration
/// (`def first[T: Eq](xs: list[T]) -> T`), and the instantiated signature at
/// a call that was instantiated (`def first(xs: list[int]) -> int`).
/// ` raises A | B`, or nothing.
pub(super) fn raises_text(a: &Analysis, raises: &[Type]) -> String {
    if raises.is_empty() {
        return String::new();
    }
    format!(" raises {}", error_names(a, raises))
}

pub(super) fn signature(a: &Analysis, f: FuncId, at: Option<Span>) -> Option<String> {
    let sig = a.typed.sigs[f.0 as usize].as_ref()?;
    let method = !a.typed.res.is_top_level(f);
    let map = at.map_or_else(Vec::new, |s| instance_map(a, s, &sig.tparams));
    let generics = if map.is_empty() && !sig.tparams.is_empty() {
        let ps: Vec<String> = sig
            .tparams
            .iter()
            .map(|p| {
                if p.eq {
                    format!("{}: Eq", p.name)
                } else if p.ord {
                    format!("{}: Ord", p.name)
                } else {
                    p.name.clone()
                }
            })
            .collect();
        format!("[{}]", ps.join(", "))
    } else {
        String::new()
    };
    let params = sig
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if method && i == 0 {
                p.name.clone()
            } else if p
                .span
                .is_some_and(|s| a.typed.param_defaults.contains_key(&s))
            {
                format!("{}: {} = ...", p.name, p.ty.subst(&map))
            } else {
                format!("{}: {}", p.name, p.ty.subst(&map))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let decl = a.typed.res.func_decl(&a.module, f);
    let head = decl.head.as_str();
    let name = &decl.name.name;
    let extern_ = if decl.external.is_some() {
        "extern "
    } else {
        ""
    };
    Some(format!(
        "{extern_}{head} {name}{generics}({params}) -> {}{}{}{}",
        sig.ret.subst(&map),
        if sig.lends { " lends" } else { "" },
        raises_text(a, &sig.raises),
        if decl.stub.is_some() { ": ..." } else { "" }
    ))
}

/// The type arguments of the generic call or construction whose callee name
/// is at `name`: the innermost instantiated call around it.
pub(super) fn instance_args(a: &Analysis, name: Span) -> Option<&Vec<Type>> {
    a.typed
        .instances
        .iter()
        .filter(|(s, _)| s.start <= name.start && name.end <= s.end)
        .min_by_key(|(s, _)| s.end - s.start)
        .map(|(_, t)| t)
}

pub(super) fn instance_map(
    a: &Analysis,
    name: Span,
    tparams: &[crate::pipeline::sema::info::TypeParamInfo],
) -> Vec<(crate::pipeline::sema::types::TypeParamId, Type)> {
    if tparams.is_empty() {
        return Vec::new();
    }
    let Some(args) = instance_args(a, name) else {
        return Vec::new();
    };
    tparams
        .iter()
        .zip(args)
        .map(|(p, t)| (p.id, t.clone()))
        .collect()
}

/// The same for a generic enum `t` constructed at `name`.
pub(super) fn instance_map_for_type(
    a: &Analysis,
    name: Span,
    t: DefId,
) -> Vec<(crate::pipeline::sema::types::TypeParamId, Type)> {
    instance_map(a, name, &a.typed.types[t.0 as usize].params)
}
