//! The bodies of `__json_enc_N`: `__v` is the value, `__out` the text so far.

use super::codegen::{call_of, wire};
use crate::pipeline::codegen::*;
use crate::pipeline::sema::info::FieldInfo;
use crate::pipeline::sema::types::Type;

impl Gen<'_> {
    /// Statements that write `val` (a Rust expression of type `&t`).
    pub(crate) fn enc(&mut self, t: &Type, val: &str, depth: usize) -> String {
        match t {
            Type::Rust(n, _) if &**n == "i64" => format!("j::write_int(__out, *{val});"),
            Type::Rust(n, _) if &**n == "f64" => format!("j::write_float(__out, *{val}, __loc);"),
            Type::Rust(n, _) if &**n == "bool" => format!("j::write_bool(__out, *{val});"),
            Type::Rust(n, _) if &**n == "Str" => format!("j::write_str(__out, &**{val});"),
            Type::Date => format!("j::write_date(__out, {val});"),
            Type::DateTime => format!("j::write_datetime(__out, {val});"),
            Type::Optional(inner) => {
                let x = format!("__x{depth}");
                let body = self.enc(inner, &x, depth + 1);
                format!(
                    "match {val} {{ ::std::option::Option::None => j::write_null(__out), ::std::option::Option::Some({x}) => {{ {body} }} }}"
                )
            }
            Type::List(inner) => {
                let (i, x) = (format!("__i{depth}"), format!("__x{depth}"));
                let body = self.enc(inner, &x, depth + 1);
                format!(
                    "__out.push('['); for ({i}, {x}) in ::ouro_rt::List::as_slice({val}).iter().enumerate() {{ j::write_sep(__out, {i}); {body} }} __out.push(']');"
                )
            }
            Type::Dict(_, inner) => {
                let (i, k, x) = (
                    format!("__i{depth}"),
                    format!("__k{depth}"),
                    format!("__x{depth}"),
                );
                let body = self.enc(inner, &x, depth + 1);
                format!(
                    "__out.push('{{'); for ({i}, ({k}, {x})) in ::ouro_rt::Dict::as_slice({val}).iter().enumerate() {{ j::write_key(__out, {i}, &**{k}); {body} }} __out.push('}}');"
                )
            }
            Type::Named(id, ..) if self.typed.is_value_type(*id) => {
                let base = self.typed.erase(t);
                self.enc(&base, val, depth)
            }
            Type::Named(..) => {
                let n = self.json_type(t);
                format!("{}(__out, {val}, __loc, __camel);", call_of(n, "enc"))
            }
            _ => unreachable!("type `{t}` isn't Json"),
        }
    }

    /// The body of the encoder of `t`, a record or enum.
    pub(crate) fn enc_body(&mut self, t: &Type) -> String {
        let Type::Named(id, _, args) = t else {
            unreachable!("only records and enums have encoders")
        };
        let typed = self.typed;
        let map = typed.types[id.0 as usize].instance(args);
        if let Some(base) = typed.base_at(*id, args) {
            return self.enc(&base, "__v", 0);
        }
        if let Some(info) = typed.enum_info(*id) {
            let name = &typed.types[id.0 as usize].name;
            let m = typed.res.type_module(*id);
            let d = item_path(typed, m, &mangle("d", name));
            let plain = info.variants.iter().all(|v| v.fields.is_empty());
            let mut arms = String::new();
            for v in &info.variants {
                let case = mangle("c", &v.name);
                let lit = str_lit(&v.name);
                if plain {
                    arms += &format!("{d}::{case} => j::write_str(__out, {lit}), ");
                    continue;
                }
                let binds: Vec<String> = v
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(i, f)| format!("{}: __f{i}", mangle("v", &f.name)))
                    .collect();
                let pat = if v.fields.is_empty() {
                    format!("{d}::{case}")
                } else {
                    format!("{d}::{case} {{ {} }}", binds.join(", "))
                };
                let body = self.enc_fields(&v.fields, &map, 1, |i| format!("__f{i}"));
                arms += &format!(
                    "{pat} => {{ __out.push('{{'); j::write_key(__out, 0, \"type\"); j::write_str(__out, {lit}); {body} __out.push('}}'); }} "
                );
            }
            return format!("match &*(__v).0 {{ {arms} }}");
        }
        let info = typed.any_record(*id).expect("a record");
        let fields = info.fields.clone();
        let body = self.enc_fields(&fields, &map, 0, |i| {
            format!("&(__v).0.{}", mangle("v", &fields[i].name))
        });
        format!("__out.push('{{'); {body} __out.push('}}');")
    }

    /// `"name": value` for each field, numbered from `first` (the number of
    /// keys already written); `val(i)` is field `i` as a `&` expression.
    fn enc_fields(
        &mut self,
        fields: &[FieldInfo],
        map: &TMap,
        first: usize,
        val: impl Fn(usize) -> String,
    ) -> String {
        let mut s = String::new();
        for (i, f) in fields.iter().enumerate() {
            let ty = generic_subst(&f.ty, map);
            let body = self.enc(&ty, &val(i), 1);
            s += &format!(
                "j::write_key(__out, {}, {}); {body} ",
                first + i,
                wire(&f.name)
            );
        }
        s
    }
}
