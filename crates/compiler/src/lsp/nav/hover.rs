//! Hover text: types, signatures and generic instantiations.

use super::*;

/// `A | B`: the names of error types.
pub(super) fn error_names(_a: &Analysis, raises: &[Type]) -> String {
    let names: Vec<String> = raises.iter().map(|t| t.to_string()).collect();
    names.join(" | ")
}

/// A type annotation as written (without its layout).
pub(super) fn type_text(t: v::TypeExpr) -> String {
    let all = |ts: &mut dyn Iterator<Item = v::TypeExpr>, sep: &str| {
        ts.map(type_text).collect::<Vec<_>>().join(sep)
    };
    match t {
        v::TypeExpr::TName(n) if n.args().len() == 0 => n.name().to_string(),
        v::TypeExpr::TName(n) => format!("{}[{}]", n.name(), all(&mut n.args(), ", ")),
        v::TypeExpr::TNone(_) => "None".into(),
        v::TypeExpr::TUnion(u) => all(&mut u.members(), " | "),
        v::TypeExpr::TFn(f) => {
            let params = all(&mut f.params().items(), ", ");
            let mut out = format!("fn({params}) -> {}", type_text(f.ret()));
            if f.lends().is_some() {
                out += " lends";
            }
            if let Some(r) = f.raises() {
                out += &format!(" raises {}", all(&mut r.types(), " | "));
            }
            out
        }
        v::TypeExpr::TParam(p) => format!(
            "{}: {}{}",
            p.name(),
            type_text(p.ty()),
            if p.default().is_some() { " = ..." } else { "" }
        ),
        v::TypeExpr::TParen(p) => format!("({})", type_text(p.inner())),
        v::TypeExpr::THole(_) => "{...}".into(),
        v::TypeExpr::TError(_) => "...".into(),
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
    let own = at.map_or_else(Vec::new, |s| instance_map(a, s, &sig.tparams));
    let owner = at.and_then(|s| a.typed.owner_instances.get(&s));
    let map = [own.clone(), owner.cloned().unwrap_or_default()].concat();
    let generics = if own.is_empty() && !sig.tparams.is_empty() {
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
    let decl = a.typed.res.func_parts(&a.tree, f);
    let head = crate::pipeline::tree::head_word(decl.kind());
    let name = decl.name();
    let extern_ = if decl.external().is_some() {
        "extern "
    } else {
        ""
    };
    Some(format!(
        "{extern_}{head} {name}{generics}({params}) -> {}{}{}{}",
        sig.ret.subst(&map),
        if sig.lends { " lends" } else { "" },
        raises_text(
            a,
            &crate::pipeline::sema::types::subst_raises(&sig.raises, &map)
        ),
        if decl.stub().is_some() { ": ..." } else { "" }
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
