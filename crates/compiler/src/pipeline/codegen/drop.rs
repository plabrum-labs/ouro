use super::*;

/// Statements that push, onto `out`, an `Rc` of every value of the type
/// `own` (the type being declared, at its own parameters) held directly in
/// `expr` (a reference to a value of type `t`): through the value itself,
/// `T | None`, list elements and tuple items.
pub(super) fn link_walk(
    t: &Type,
    expr: &str,
    own: DefId,
    group: &[DefId],
    depth: usize,
    typed: &Typed,
) -> String {
    match t {
        Type::Named(id, _, args) => {
            if let Some(base) = typed.base_at(*id, args) {
                return link_walk(&base, expr, own, group, depth, typed);
            }
            if group.contains(id) {
                let reap = item_path(
                    typed,
                    typed.res.type_module(*id),
                    &mangle("z", &typed.types[id.0 as usize].name),
                );
                return format!(
                    "{{ let __r = ({expr}).0.rc(); out.push(::std::boxed::Box::new(move |out| {reap}(__r, out))); }}"
                );
            }
            let own_params = &typed.types[own.0 as usize].params;
            let same = *id == own
                && args.len() == own_params.len()
                && args
                    .iter()
                    .zip(own_params)
                    .all(|(a, p)| matches!(a, Type::Param(_, n) if **n == *p.name));
            if same {
                format!("out.push(({expr}).0.rc());")
            } else {
                String::new()
            }
        }
        Type::Optional(inner) => {
            let x = format!("__x{depth}");
            let body = link_walk(inner, &x, own, group, depth + 1, typed);
            if body.is_empty() {
                return body;
            }
            format!("if let ::std::option::Option::Some({x}) = {expr} {{ {body} }}")
        }
        Type::List(inner) => {
            let x = format!("__x{depth}");
            let body = link_walk(inner, &x, own, group, depth + 1, typed);
            if body.is_empty() {
                return body;
            }
            format!("for {x} in ({expr}).freed_on_drop() {{ {body} }}")
        }
        Type::Union(ts) => ts
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let x = format!("__x{depth}");
                let body = link_walk(m, &x, own, group, depth + 1, typed);
                (!body.is_empty()).then(|| {
                    format!(
                        "if let ::ouro_rt::U{}::M{i}({x}) = {expr} {{ {body} }}",
                        ts.len()
                    )
                })
            })
            .collect::<Vec<_>>()
            .join(" "),
        Type::Dict(k, v) => {
            let x = format!("__x{depth}");
            let body = link_walk(
                &Type::Tuple(vec![(**k).clone(), (**v).clone()]),
                &x,
                own,
                group,
                depth + 1,
                typed,
            );
            if body.is_empty() {
                return body;
            }
            format!("for {x} in ({expr}).freed_on_drop() {{ {body} }}")
        }
        Type::Tuple(ts) => ts
            .iter()
            .enumerate()
            .map(|(i, t)| link_walk(t, &format!("(&({expr}).{i})"), own, group, depth, typed))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// The body of the closure given to `Link::release` for type `id`, or `None`
/// when the type never holds itself (so it keeps the plain `Rc`).
pub(crate) fn drop_walk(typed: &Typed, id: DefId) -> Option<String> {
    let group = drop_group(typed, id);
    let d = mangle("d", &typed.types[id.0 as usize].name);
    let mut arms = Vec::new();
    if let Some(info) = typed.enum_info(id) {
        for v in &info.variants {
            let mut binds = Vec::new();
            let mut body = Vec::new();
            for (i, f) in v.fields.iter().enumerate() {
                let w = link_walk(&f.ty, &format!("__f{i}"), id, &group, 0, typed);
                if !w.is_empty() {
                    binds.push(format!("{}: __f{i}", mangle("v", &f.name)));
                    body.push(w);
                }
            }
            if !body.is_empty() {
                arms.push(format!(
                    "{d}::{} {{ {}, .. }} => {{ {} }}",
                    mangle("c", &v.name),
                    binds.join(", "),
                    body.join(" ")
                ));
            }
        }
        if arms.is_empty() {
            return None;
        }
        Some(format!(
            "match d {{ {} #[allow(unreachable_patterns)] _ => {{}} }}",
            arms.iter().map(|a| format!("{a},")).collect::<String>()
        ))
    } else {
        let info = typed.record(id)?;
        for f in &info.fields {
            let w = link_walk(
                &f.ty,
                &format!("(&d.{})", mangle("v", &f.name)),
                id,
                &group,
                0,
                typed,
            );
            if !w.is_empty() {
                arms.push(w);
            }
        }
        if arms.is_empty() {
            return None;
        }
        Some(arms.join(" "))
    }
}

/// The types that hold each other with `id`, when that is more than `id`
/// alone: those reachable from `id` through fields that can reach `id`
/// again. Empty when `id` or any of them is generic (such a type keeps the
/// plain self-recursion handling).
pub(super) fn drop_group(typed: &Typed, id: DefId) -> Vec<DefId> {
    pub(super) fn held(t: &Type, typed: &Typed, out: &mut Vec<DefId>) {
        match t {
            Type::Named(id, _, args) => match typed.base_at(*id, args) {
                Some(base) => held(&base, typed, out),
                None => out.push(*id),
            },
            Type::Optional(inner) | Type::List(inner) => held(inner, typed, out),
            Type::Dict(k, v) => {
                held(k, typed, out);
                held(v, typed, out);
            }
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().for_each(|t| held(t, typed, out)),
            _ => {}
        }
    }
    let edges = |id: DefId| -> Vec<DefId> {
        let mut out = Vec::new();
        if let Some(info) = typed.enum_info(id) {
            for v in &info.variants {
                for f in &v.fields {
                    held(&f.ty, typed, &mut out);
                }
            }
        } else if let Some(info) = typed.record(id) {
            for f in &info.fields {
                held(&f.ty, typed, &mut out);
            }
        }
        out.retain(|t| typed.enum_info(*t).is_some() || typed.record(*t).is_some());
        out
    };
    let reach = |from: DefId| -> Vec<DefId> {
        let mut seen: Vec<DefId> = Vec::new();
        let mut todo = edges(from);
        while let Some(t) = todo.pop() {
            if !seen.contains(&t) {
                seen.push(t);
                todo.extend(edges(t));
            }
        }
        seen
    };
    let group: Vec<DefId> = reach(id)
        .into_iter()
        .filter(|&t| t == id || reach(t).contains(&id))
        .collect();
    let plain = |t: &DefId| typed.types[t.0 as usize].params.is_empty();
    if group.len() > 1 && group.iter().all(plain) {
        group
    } else {
        Vec::new()
    }
}

/// `type` of the `Rc` field of a wrapper: a [`::ouro_rt::Link`] for a type
/// that holds itself, else a plain `Rc`.
pub(crate) fn rc_field(recursive: bool, d: &str) -> String {
    if recursive {
        format!("::ouro_rt::Link<{d}>")
    } else {
        format!("::std::rc::Rc<{d}>")
    }
}
