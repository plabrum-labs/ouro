//! The bodies the compiler writes for the library's `parse` and `render`,
//! over the runtime's JSON parser and writers.

use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::Type;
use crate::pipeline::tree::v;

pub(crate) fn is_value_stub(name: &str) -> bool {
    matches!(
        name,
        "parse" | "render" | "camel_text" | "parse_date" | "parse_datetime"
    )
}

impl Gen<'_> {
    pub(crate) fn json_value_stub(&mut self, decl: v::DeclParts) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked function has a signature");
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|p| format!("{}: {}", mangle("v", &p.name), rust_type(&p.ty, self.typed)))
            .collect();
        let name = decl.name().text();
        let ret = rust_type(&sig.ret, self.typed);
        let (ret, body) = match name {
            "parse" => (
                format!("::std::result::Result<{ret}, crate::__Raised>"),
                self.json_parse_body(&sig.ret),
            ),
            "render" => {
                let loc = self.loc(decl.name().span());
                (ret, self.json_render_body(&sig.params[0].ty, &loc))
            }
            "camel_text" => (
                ret,
                "::ouro_rt::Str::from(::ouro_rt::json::camel(&v_text))".to_string(),
            ),
            "parse_date" => (ret, "::ouro_rt::json::parse_date(&v_text)".to_string()),
            _ => (ret, "::ouro_rt::json::parse_datetime(&v_text)".to_string()),
        };
        self.line(&format!(
            "pub(crate) fn {}({}) -> {ret} {{ {body} }}",
            mangle("f", name),
            params.join(", ")
        ));
    }

    fn json_parse_body(&self, value: &Type) -> String {
        let Type::Named(id, ..) = value else {
            unreachable!("parse returns a JsonValue")
        };
        let wrapper = rust_type(value, self.typed);
        let data = wrapper.replace("e_JsonValue", "d_JsonValue");
        let new = self.rc_new(*id);
        let ve = self.validation_error_parts();
        let mk = |case: &str| format!("{wrapper}({new}({data}::c_{case}))");
        let mk_with =
            |case: &str, fields: &str| format!("{wrapper}({new}({data}::{case} {fields}))");
        format!(
            "fn conv(v: &::ouro_rt::json::Value) -> {wrapper} {{ use ::ouro_rt::json::Value as V; match v {{ \
             V::Null => {null}, \
             V::Bool(b) => {bool}, \
             V::Number(n) => {{ match n.parse::<i64>() {{ \
                 ::std::result::Result::Ok(i) if !n.contains(['.', 'e', 'E']) => {int}, \
                 _ => {{ let x: f64 = n.parse().unwrap_or(f64::NAN); {float} }} }} }}, \
             V::String(s) => {text}, \
             V::Array(a) => {{ let items = ::ouro_rt::List::from_vec(a.iter().map(conv).collect()); {array} }}, \
             V::Object(o) => {{ let members = ::ouro_rt::Dict::from_vec(o.iter().map(|(k, x)| (::ouro_rt::Str::from(k.as_str()), conv(x))).collect()); {object} }}, \
             }} }} \
             match ::ouro_rt::json::parse(&v_text) {{ \
                 ::std::result::Result::Ok(v) => ::std::result::Result::Ok(conv(&v)), \
                 ::std::result::Result::Err(e) => {{ \
                     let mut p = ::ouro_rt::json::Problems::new(); p.not_json(&e); \
                     let __ps: ::std::vec::Vec<_> = p.into_vec().into_iter().map(|(__a, __b)| {{ {problem} }}).collect(); \
                     ::std::result::Result::Err(<{err_ty} as crate::__Error>::raise({error})) }} }}",
            null = mk("Null"),
            bool = mk_with("c_Bool", "{ v_value: *b }"),
            int = mk_with("c_Int", "{ v_value: i }"),
            float = mk_with("c_Float", "{ v_value: x }"),
            text = mk_with("c_Text", "{ v_value: ::ouro_rt::Str::from(s.as_str()) }"),
            array = mk_with("c_Array", "{ v_items: items }"),
            object = mk_with("c_Object", "{ v_members: members }"),
            problem = ve.problem,
            err_ty = ve.rust_type,
            error = ve.error,
        )
    }

    fn json_render_body(&self, value: &Type, loc: &str) -> String {
        let wrapper = rust_type(value, self.typed);
        let data = wrapper.replace("e_JsonValue", "d_JsonValue");
        format!(
            "fn w(out: &mut ::std::string::String, v: &{wrapper}, loc: &::ouro_rt::Loc) {{ use ::ouro_rt::json as j; match &*v.0 {{ \
             {data}::c_Null => j::write_null(out), \
             {data}::c_Bool {{ v_value, .. }} => j::write_bool(out, *v_value), \
             {data}::c_Int {{ v_value, .. }} => j::write_int(out, *v_value), \
             {data}::c_Float {{ v_value, .. }} => j::write_float(out, *v_value, loc), \
             {data}::c_Text {{ v_value, .. }} => j::write_str(out, v_value), \
             {data}::c_Array {{ v_items, .. }} => {{ out.push('['); for (i, x) in v_items.as_slice().iter().enumerate() {{ j::write_sep(out, i); w(out, x, loc); }} out.push(']'); }}, \
             {data}::c_Object {{ v_members, .. }} => {{ out.push('{{'); for (i, (k, x)) in v_members.as_slice().iter().enumerate() {{ j::write_key(out, i, k); w(out, x, loc); }} out.push('}}'); }}, \
             _ => ::std::unreachable!() }} }} \
             let mut out = ::std::string::String::new(); w(&mut out, &v_value, &::ouro_rt::json::caller({loc})); ::ouro_rt::Str::from(out)"
        )
    }
}
