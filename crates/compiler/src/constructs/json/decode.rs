//! The bodies of `__json_dec_N`: `__v` is the `&Value`, `__p` the problems.
//! A body returns `None` when something under it was wrong (the problem is
//! already in `__p`).

use super::codegen::{call_of, wire};
use crate::pipeline::codegen::*;
use crate::pipeline::sema::info::FieldInfo;
use crate::pipeline::sema::types::{DefId, Type};

impl Gen<'_> {
    /// An `Option<t>` expression decoding `v` (a `&Value` expression).
    pub(crate) fn dec(&mut self, t: &Type, v: &str, depth: usize) -> String {
        match t {
            Type::Rust(n, _) if &**n == "i64" => format!("j::decode_int({v}, __p)"),
            Type::Rust(n, _) if &**n == "f64" => format!("j::decode_float({v}, __p)"),
            Type::Rust(n, _) if &**n == "bool" => format!("j::decode_bool({v}, __p)"),
            Type::Rust(n, _) if &**n == "Str" => format!("j::decode_str({v}, __p)"),
            Type::Date => format!("j::decode_date({v}, __p)"),
            Type::DateTime => format!("j::decode_datetime({v}, __p)"),
            Type::Optional(inner) => {
                let body = self.dec(inner, v, depth + 1);
                format!(
                    "if ::std::matches!({v}, j::Value::Null) {{ ::std::option::Option::Some(::std::option::Option::None) }} else {{ ::std::option::Option::map({body}, ::std::option::Option::Some) }}"
                )
            }
            Type::List(inner) => {
                let (i, x, out, ok) = (
                    format!("__i{depth}"),
                    format!("__x{depth}"),
                    format!("__l{depth}"),
                    format!("__ok{depth}"),
                );
                let body = self.dec(inner, &x, depth + 1);
                format!(
                    "match j::expect_array({v}, __p) {{ ::std::option::Option::None => ::std::option::Option::None, ::std::option::Option::Some(__items) => {{ let mut {out} = ::std::vec::Vec::new(); let mut {ok} = true; for ({i}, {x}) in __items.iter().enumerate() {{ __p.push_index({i}); match {body} {{ ::std::option::Option::Some(__y) => {out}.push(__y), ::std::option::Option::None => {ok} = false }} __p.pop(); }} if {ok} {{ ::std::option::Option::Some(::ouro_rt::List::from_vec({out})) }} else {{ ::std::option::Option::None }} }} }}"
                )
            }
            Type::Dict(_, inner) => {
                let (k, x, out, ok) = (
                    format!("__k{depth}"),
                    format!("__x{depth}"),
                    format!("__l{depth}"),
                    format!("__ok{depth}"),
                );
                let body = self.dec(inner, &x, depth + 1);
                format!(
                    "match j::expect_object({v}, __p) {{ ::std::option::Option::None => ::std::option::Option::None, ::std::option::Option::Some(__items) => {{ let mut {out} = ::std::vec::Vec::new(); let mut {ok} = true; for ({k}, {x}) in __items.iter() {{ __p.push_field({k}); match {body} {{ ::std::option::Option::Some(__y) => {out}.push((::ouro_rt::Str::from({k}.as_str()), __y)), ::std::option::Option::None => {ok} = false }} __p.pop(); }} if {ok} {{ ::std::option::Option::Some(::ouro_rt::Dict::from_vec({out})) }} else {{ ::std::option::Option::None }} }} }}"
                )
            }
            Type::Named(id, ..) if self.typed.is_value_type(*id) => {
                let base = self.typed.erase(t);
                self.dec(&base, v, depth)
            }
            Type::Named(..) => {
                let n = self.json_type(t);
                format!("{}({v}, __p, __camel)", call_of(n, "dec"))
            }
            _ => unreachable!("type `{t}` isn't Json"),
        }
    }

    /// The body of the decoder of `t`, a record or enum.
    pub(crate) fn dec_body(&mut self, t: &Type) -> String {
        let Type::Named(id, _, args) = t else {
            unreachable!("only records and enums have decoders")
        };
        let typed = self.typed;
        let map = typed.types[id.0 as usize].instance(args);
        if let Some(base) = typed.base_at(*id, args) {
            return self.dec_wrap(*id, &base);
        }
        if let Some(info) = typed.enum_info(*id) {
            return self.dec_enum(*id, args, &map, info.variants.clone());
        }
        let fields = typed.any_record(*id).expect("a record").fields.clone();
        let known: Vec<String> = fields.iter().map(|f| wire(&f.name)).collect();
        let build = |g: &Self, parts: &[String]| g.build(*id, parts, args);
        let body = self.dec_fields(&fields, &map, &known, build);
        format!("let __f = j::expect_object(__v, __p)?; {body}")
    }

    /// A wrapping record: decode the base, then run its `check`.
    fn dec_wrap(&mut self, id: DefId, base: &Type) -> String {
        let inner = self.dec(base, "__v", 0);
        let Some(info) = self.typed.any_record(id) else {
            return inner;
        };
        let (Some(check), Some(invalid)) = (info.checked, info.invalid) else {
            return inner;
        };
        let iname = self.typed.types[invalid.0 as usize].name.clone();
        let inv = Type::Named(invalid, iname.as_str().into(), Vec::new());
        let inv = rust_type(&inv, self.typed);
        let path = self.method_path(check);
        format!(
            "match {inner} {{ ::std::option::Option::None => ::std::option::Option::None, ::std::option::Option::Some(__w) => match {path}(__w.clone()) {{ ::std::result::Result::Ok(_) => ::std::option::Option::Some(__w), ::std::result::Result::Err(__e) => {{ if let ::std::option::Option::Some(__i) = <{inv} as crate::__Error>::caught(&__e) {{ __p.add(&__i.0.v_message); }} ::std::option::Option::None }} }} }}"
        )
    }

    /// A plain enum is its case name; a payload enum an object whose `type`
    /// picks the case.
    fn dec_enum(
        &mut self,
        id: DefId,
        args: &[Type],
        map: &TMap,
        variants: Vec<crate::pipeline::sema::info::VariantInfo>,
    ) -> String {
        let plain = variants.iter().all(|v| v.fields.is_empty());
        let mut arms = String::new();
        if plain {
            for (i, v) in variants.iter().enumerate() {
                let built = self.build_variant(id, i, &[], args);
                arms += &format!(
                    "{} => ::std::option::Option::Some({built}), ",
                    str_lit(&v.name)
                );
            }
            return format!(
                "match __v {{ j::Value::String(__s) => match __s.as_str() {{ {arms} _ => {{ __p.unknown_case(__s); ::std::option::Option::None }} }}, _ => {{ __p.wrong_kind(\"a string\", __v); ::std::option::Option::None }} }}"
            );
        }
        for (i, v) in variants.iter().enumerate() {
            let mut known = vec![str_lit("type")];
            known.extend(v.fields.iter().map(|f| wire(&f.name)));
            let build = |g: &Self, parts: &[String]| g.build_variant(id, i, parts, args);
            let body = self.dec_fields(&v.fields, map, &known, build);
            arms += &format!("{} => {{ {body} }} ", str_lit(&v.name));
        }
        format!(
            "let __f = j::expect_object(__v, __p)?; match j::field(__f, \"type\") {{ ::std::option::Option::None => {{ __p.missing(\"type\"); ::std::option::Option::None }} ::std::option::Option::Some(j::Value::String(__s)) => match __s.as_str() {{ {arms} _ => {{ __p.push_field(\"type\"); __p.unknown_case(__s); __p.pop(); ::std::option::Option::None }} }}, ::std::option::Option::Some(__o) => {{ __p.push_field(\"type\"); __p.wrong_kind(\"a string\", __o); __p.pop(); ::std::option::Option::None }} }}"
        )
    }

    /// Decode each field of object `__f`, rejecting any key not in `known`,
    /// then build the value with `build` from the `v_name: value` parts.
    fn dec_fields(
        &mut self,
        fields: &[FieldInfo],
        map: &TMap,
        known: &[String],
        build: impl Fn(&Self, &[String]) -> String,
    ) -> String {
        let mut s = format!("j::reject_unknown(__f, &[{}], __p); ", known.join(", "));
        for (i, f) in fields.iter().enumerate() {
            let ty = generic_subst(&f.ty, map);
            let key = wire(&f.name);
            let body = self.dec(&ty, "__x", 1);
            let absent = match &f.default {
                Some(default) => {
                    let d = self.expr(v::Expr::of(default));
                    format!("::std::option::Option::Some({d})")
                }
                None => {
                    format!("{{ __p.missing({key}); ::std::option::Option::None }}")
                }
            };
            s += &format!(
                "let __d{i} = match j::field(__f, {key}) {{ ::std::option::Option::Some(__x) => {{ __p.push_field({key}); let __r = {body}; __p.pop(); __r }} ::std::option::Option::None => {absent} }}; "
            );
        }
        let parts: Vec<String> = fields
            .iter()
            .enumerate()
            .map(|(i, f)| format!("{}: __a{i}", mangle("v", &f.name)))
            .collect();
        let built = build(self, &parts);
        if fields.is_empty() {
            return format!("{s}::std::option::Option::Some({built})");
        }
        let pats: Vec<String> = (0..fields.len())
            .map(|i| format!("::std::option::Option::Some(__a{i})"))
            .collect();
        let vals: Vec<String> = (0..fields.len()).map(|i| format!("__d{i}")).collect();
        s += &format!(
            "match ({},) {{ ({},) => ::std::option::Option::Some({built}), _ => ::std::option::Option::None }}",
            vals.join(", "),
            pats.join(", ")
        );
        s
    }
}
