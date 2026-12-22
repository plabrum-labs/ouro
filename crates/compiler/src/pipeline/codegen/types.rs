use super::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::types::Keys;

/// The Rust type for an Ouro type. A record that wraps a value is erased
/// to the value's type.
pub fn rust_type(t: &Type, typed: &Typed) -> String {
    match t {
        Type::None | Type::TypeOf(_) => "()".into(),
        Type::Optional(t) => format!("::std::option::Option<{}>", rust_type(t, typed)),
        Type::List(t) => format!("::ouro_rt::List<{}>", rust_type(t, typed)),
        Type::Dict(k, v) => format!(
            "::ouro_rt::Dict<{}, {}>",
            rust_type(k, typed),
            rust_type(v, typed)
        ),
        Type::Tuple(ts) => {
            let ts: Vec<String> = ts.iter().map(|t| rust_type(t, typed)).collect();
            format!("({},)", ts.join(", "))
        }
        Type::Union(ts) => {
            let ts: Vec<String> = ts.iter().map(|t| rust_type(t, typed)).collect();
            format!("::ouro_rt::U{}<{}>", ts.len(), ts.join(", "))
        }
        Type::Named(id, name, args) => match typed.base_at(*id, args) {
            Some(base) => rust_type(&base, typed),
            None => {
                let prefix = if typed.enum_info(*id).is_some() {
                    "e"
                } else if typed.contract(*id).is_some() {
                    "c"
                } else {
                    "r"
                };
                let path = item_path(typed, typed.res.type_module(*id), &mangle(prefix, name));
                format!("{path}{}", generics(args, typed))
            }
        },
        Type::Param(_, name) => mangle("t", name),
        Type::Rust(..) => crate::constructs::rust::rust_type(t, &|a| rust_type(a, typed)),
        Type::Fn {
            params,
            ret,
            lends,
            keys,
            ..
        } => format!(
            "::ouro_rt::Func<{}>",
            fn_dyn_keys(params, ret, *lends, keys, typed)
        ),
        Type::Error => {
            unreachable!("type `{t}` reached codegen")
        }
    }
}

/// `dyn Fn(A, B) -> Result<R, __Raised>`: every function value returns a
/// `Result`, whatever it raises, so function types that differ only in
/// `raises` share one representation. A lending function returns
/// `Result<(), __Raised>` and takes the borrower as its last parameter.
pub(crate) fn fn_dyn(params: &[Type], ret: &Type, lends: bool, typed: &Typed) -> String {
    fn_dyn_keys(params, ret, lends, &Keys::default(), typed)
}

/// [`fn_dyn`], where a parameter with a default in `keys` is an `Option`.
pub(crate) fn fn_dyn_keys(
    params: &[Type],
    ret: &Type,
    lends: bool,
    keys: &Keys,
    typed: &Typed,
) -> String {
    let mut ps: Vec<String> = params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let t = rust_type(p, typed);
            if keys.default_at(i) {
                format!("::std::option::Option<{t}>")
            } else {
                t
            }
        })
        .collect();
    if lends {
        ps.push(with_type(ret, typed));
        return format!(
            "dyn ::std::ops::Fn({}) -> ::std::result::Result<(), crate::__Raised>",
            ps.join(", ")
        );
    }
    format!(
        "dyn ::std::ops::Fn({}) -> ::std::result::Result<{}, crate::__Raised>",
        ps.join(", "),
        rust_type(ret, typed)
    )
}

/// `&mut dyn FnMut(T) -> Result<(), __Raised>`: the borrower a lending
/// function calls with its value.
pub(crate) fn with_type(lent: &Type, typed: &Typed) -> String {
    format!(
        "&mut dyn ::std::ops::FnMut({}) -> ::std::result::Result<(), crate::__Raised>",
        rust_type(lent, typed)
    )
}

pub(crate) type TMap = [(TypeParamId, Type)];

/// `t` as generic code sees it: parameters replaced without flattening, so
/// `T | None` at `T = int | None` is `Option<Option<i64>>`.
pub(crate) fn generic_subst(t: &Type, map: &TMap) -> Type {
    match t {
        Type::Param(id, _) => map
            .iter()
            .find(|(p, _)| p == id)
            .map_or_else(|| t.clone(), |(_, a)| a.clone()),
        Type::Optional(i) => Type::Optional(Box::new(generic_subst(i, map))),
        Type::List(i) => Type::List(Box::new(generic_subst(i, map))),
        Type::Dict(k, v) => Type::Dict(
            Box::new(generic_subst(k, map)),
            Box::new(generic_subst(v, map)),
        ),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| generic_subst(t, map)).collect()),
        Type::Union(ts) => Type::Union(ts.iter().map(|t| generic_subst(t, map)).collect()),
        Type::Named(id, n, args) => Type::Named(
            *id,
            n.clone(),
            args.iter().map(|t| generic_subst(t, map)).collect(),
        ),
        Type::Fn {
            params,
            ret,
            raises,
            lends,
            keys,
        } => Type::Fn {
            params: params.iter().map(|t| generic_subst(t, map)).collect(),
            ret: Box::new(generic_subst(ret, map)),
            raises: raises.clone(),
            lends: *lends,
            keys: keys.clone(),
        },
        _ => t.clone(),
    }
}

/// `d`, a union or an optional union, as generic code lays it out at
/// instance `map`: the members in declared order, each substituted.
fn union_layout(d: &Type, map: &TMap) -> Option<(Type, Vec<Type>)> {
    let (optional, ts) = match d {
        Type::Union(ts) => (false, ts),
        Type::Optional(i) => match &**i {
            Type::Union(ts) => (true, ts),
            _ => return None,
        },
        _ => return None,
    };
    let u = Type::Union(ts.iter().map(|t| t.subst(map)).collect());
    Some((
        if optional {
            Type::Optional(Box::new(u))
        } else {
            u
        },
        ts.clone(),
    ))
}

/// Whether a value of declared type `d` differs between generic code and
/// the flattened value at instance `map`: a `T | None` with `T` optional, or
/// a union whose members, laid out in declared order, aren't its normal form.
pub(crate) fn needs_conv(d: &Type, map: &TMap) -> bool {
    if let Some((layout, ts)) = union_layout(d, map) {
        return layout != d.subst(map) || ts.iter().any(|t| needs_conv(t, map));
    }
    match d {
        Type::Optional(i) => {
            if let Type::Param(p, _) = &**i {
                if let Some((_, a)) = map.iter().find(|(q, _)| q == p) {
                    if matches!(a, Type::Optional(_) | Type::None) {
                        return true;
                    }
                }
            }
            needs_conv(i, map)
        }
        Type::List(i) => needs_conv(i, map),
        Type::Dict(k, v) => needs_conv(k, map) || needs_conv(v, map),
        Type::Tuple(ts) => ts.iter().any(|t| needs_conv(t, map)),
        _ => false,
    }
}

/// Convert `code`, a value of declared type `d`, between the flattened
/// value (`to_generic = false`: from generic code to outside) and the
/// generic representation, where `T | None` at an optional `T` is a nested
/// `Option<Option<..>>`. Flattening drops one layer; the other direction
/// wraps a present value in `Some`.
pub(crate) fn conv(code: String, d: &Type, map: &TMap, to_generic: bool, depth: usize) -> String {
    if !needs_conv(d, map) {
        return code;
    }
    let c = format!("__c{depth}");
    if let Some((layout, ts)) = union_layout(d, map) {
        let normal = d.subst(map);
        let members = |code: String, to_generic: bool| {
            if !ts.iter().any(|t| needs_conv(t, map)) {
                return code;
            }
            let n = ts.len();
            let arms: Vec<String> = ts
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    format!(
                        "::ouro_rt::U{n}::M{i}({c}) => ::ouro_rt::U{n}::M{i}({})",
                        conv(c.clone(), t, map, to_generic, depth + 1)
                    )
                })
                .collect();
            if matches!(d, Type::Optional(_)) {
                format!(
                    "::std::option::Option::map({code}, |{c}| match {c} {{ {} }})",
                    arms.join(", ")
                )
            } else {
                format!("match {code} {{ {} }}", arms.join(", "))
            }
        };
        return if to_generic {
            members(relayout(code, &normal, &layout), true)
        } else {
            relayout(members(code, false), &layout, &normal)
        };
    }
    match d {
        Type::Optional(i) => {
            if let Type::Param(p, _) = &**i {
                match map.iter().find(|(q, _)| q == p).map(|(_, a)| a) {
                    Some(Type::Optional(_)) => {
                        return if to_generic {
                            format!(
                                "::std::option::Option::map({code}, ::std::option::Option::Some)"
                            )
                        } else {
                            format!("::std::option::Option::flatten({code})")
                        };
                    }
                    Some(Type::None) => {
                        return if to_generic {
                            format!("{{ let _: () = {code}; ::std::option::Option::None }}")
                        } else {
                            format!("{{ let _: ::std::option::Option<()> = {code}; }}")
                        };
                    }
                    _ => {}
                }
            }
            format!(
                "::std::option::Option::map({code}, |{c}| {})",
                conv(c.clone(), i, map, to_generic, depth + 1)
            )
        }
        Type::List(i) => format!(
            "::ouro_rt::List::map(&{code}, |{c}| {})",
            conv(c.clone(), i, map, to_generic, depth + 1)
        ),
        Type::Dict(k, v) => format!(
            "::ouro_rt::Dict::map(&{code}, |{c}k, {c}v| ({}, {}))",
            conv(format!("{c}k"), k, map, to_generic, depth + 1),
            conv(format!("{c}v"), v, map, to_generic, depth + 1)
        ),
        Type::Tuple(ts) => {
            let parts: Vec<String> = ts
                .iter()
                .enumerate()
                .map(|(i, t)| conv(format!("{c}.{i}"), t, map, to_generic, depth + 1))
                .collect();
            format!("{{ let {c} = {code}; ({},) }}", parts.join(", "))
        }
        _ => code,
    }
}

/// `code`, a value of type `from`, as a value of `to`: the same set of
/// values laid out differently (`T | Problems` with `T = Foo` has its members
/// in another order, with `T = int | None` it is `Option<U2<..>>`). A value
/// of `from` that can't occur in `to` is unreachable.
pub(crate) fn relayout(code: String, from: &Type, to: &Type) -> String {
    if from == to {
        return code;
    }
    match from {
        Type::Optional(i) => format!(
            "match {code} {{ ::std::option::Option::None => {}, ::std::option::Option::Some(__r) => {} }}",
            inject_none(to),
            relayout("__r".into(), i, to)
        ),
        Type::Union(ms) => {
            let n = ms.len();
            let arms: Vec<String> = ms
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    format!(
                        "::ouro_rt::U{n}::M{i}(__r) => {}",
                        relayout("__r".into(), m, to)
                    )
                })
                .collect();
            format!("match {code} {{ {} }}", arms.join(", "))
        }
        Type::None => format!("{{ let _: () = {code}; {} }}", inject_none(to)),
        _ => inject(&code, from, to).unwrap_or_else(|| format!("{{ let _ = {code}; ::std::unreachable!() }}")),
    }
}

/// `relayout` of what a hook returns: inside the `Ok` when the hook raises.
pub(crate) fn relayout_result(code: String, raises: bool, from: &Type, to: &Type) -> String {
    if !raises || from == to {
        return relayout(code, from, to);
    }
    format!("{code}.map(|__x| {})", relayout("__x".into(), from, to))
}

/// `code` of the leaf type `c` as a value of `to`, if `to` has a place for it.
fn inject(code: &str, c: &Type, to: &Type) -> Option<String> {
    if c == to {
        return Some(code.to_string());
    }
    match to {
        Type::Optional(t) => {
            inject(code, c, t).map(|v| format!("::std::option::Option::Some({v})"))
        }
        Type::Union(ms) => {
            let n = ms.len();
            ms.iter()
                .position(|m| m == c)
                .into_iter()
                .chain(0..n)
                .find_map(|i| {
                    inject(code, c, &ms[i]).map(|v| format!("::ouro_rt::U{n}::M{i}({v})"))
                })
        }
        _ => None,
    }
}

/// `None` as a value of `to`.
fn inject_none(to: &Type) -> String {
    fn go(to: &Type) -> Option<String> {
        match to {
            Type::None => Some("()".into()),
            Type::Optional(_) => Some("::std::option::Option::None".into()),
            Type::Union(ms) => {
                let n = ms.len();
                ms.iter()
                    .enumerate()
                    .find_map(|(i, m)| go(m).map(|v| format!("::ouro_rt::U{n}::M{i}({v})")))
            }
            _ => None,
        }
    }
    go(to).unwrap_or_else(|| "::std::unreachable!()".into())
}

/// The instance map of generic type `t` (a record, enum or contract type).
pub(crate) fn type_map(typed: &Typed, t: &Type) -> Vec<(TypeParamId, Type)> {
    match t {
        Type::Named(id, _, args) => typed.types[id.0 as usize].instance(args),
        _ => Vec::new(),
    }
}

/// `::<A, B>` for type arguments, or nothing when there are none.
pub(crate) fn turbofish(args: &[Type], typed: &Typed) -> String {
    if args.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = args.iter().map(|a| rust_type(a, typed)).collect();
    format!("::<{}>", parts.join(", "))
}

/// `<A, B>` for type arguments, or nothing when there are none.
pub(crate) fn generics(args: &[Type], typed: &Typed) -> String {
    if args.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = args.iter().map(|a| rust_type(a, typed)).collect();
    format!("<{}>", parts.join(", "))
}

/// The parameters of contract `id` that no constant or hook mentions except
/// through the contract itself (an error type used only in `raises`): the
/// struct holds a marker for each.
pub(crate) fn phantom_params(id: DefId, typed: &Typed) -> Vec<usize> {
    let Some(info) = typed.contract(id) else {
        return Vec::new();
    };
    let mut tys: Vec<&Type> = info.consts.iter().map(|k| &k.ty).collect();
    for h in &info.hooks {
        if let Some(sig) = &typed.sigs[h.func.0 as usize] {
            tys.extend(sig.params.iter().map(|p| &p.ty));
            tys.push(&sig.ret);
        }
    }
    typed.types[id.0 as usize]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| !tys.iter().any(|t| t.mentions(p.id)))
        .map(|(k, _)| k)
        .collect()
}

/// The declared generic parameters of a Rust item: `<t_T: Clone, ...>`.
/// `eq`: also require `PartialEq` of the parameters declared `T: Eq`.
pub(crate) fn generic_params(
    params: &[crate::pipeline::sema::info::TypeParamInfo],
    bounds: bool,
    typed: &Typed,
) -> String {
    if params.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = params
        .iter()
        .map(|p| {
            let n = mangle("t", &p.name);
            // A type parameter that stands for an error type can be raised
            // and caught through the program's `__Error` trait.
            let err = if typed.error_params.contains(&p.id) {
                " + crate::__Error"
            } else {
                ""
            };
            let traits: String = typed
                .param_contracts
                .get(&p.id)
                .into_iter()
                .flatten()
                .map(|(c, args)| {
                    let shown = if typed.res.known(Known::Display) == Some(*c) {
                        " + ::ouro_rt::Show"
                    } else {
                        ""
                    };
                    format!(
                        "{shown} + {}{}",
                        contract_trait_path(typed, *c),
                        generics(args, typed)
                    )
                })
                .collect();
            match (bounds, p.eq, p.ord) {
                (false, ..) => n,
                (true, true, _) => {
                    format!("{n}: Clone + PartialEq + 'static + ::ouro_rt::Nullable{err}{traits}")
                }
                (true, false, true) => format!(
                    "{n}: Clone + PartialOrd + ::ouro_rt::Key + ::ouro_rt::Show + 'static + ::ouro_rt::Nullable{err}{traits}"
                ),
                (true, false, false) => {
                    format!("{n}: Clone + 'static + ::ouro_rt::Nullable{err}{traits}")
                }
            }
        })
        .collect();
    format!("<{}>", parts.join(", "))
}

fn contract_trait_path(typed: &Typed, id: DefId) -> String {
    let name = &typed.types[id.0 as usize].name;
    item_path(typed, typed.res.type_module(id), &mangle("k", name))
}
