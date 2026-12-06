//! Code generation for `encode` and `decode`: one `__json_enc_N` and one
//! `__json_dec_N` per concrete type reached from a call site, in the
//! generated module `crate::__json`. The types are collected while the
//! program is generated and the functions written at the end, following
//! fields recursively. `encode.rs` and `decode.rs` write the bodies.

use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::{DefId, Type};

/// The path of the generated module.
const MOD: &str = "crate::__json";

impl Gen<'_> {
    /// The number of the functions for `t`, registering it if new.
    pub(crate) fn json_type(&mut self, t: &Type) -> usize {
        if let Some(i) = self.json.iter().position(|u| u == t) {
            return i;
        }
        self.json.push(t.clone());
        self.json.len() - 1
    }

    /// `v.encode()`: `recv` is the Rust of `v`.
    /// `camel` is the Rust `bool` expression for `names=Names.Camel`.
    pub(crate) fn json_encode_call(
        &mut self,
        t: &Type,
        recv: &str,
        loc: &str,
        camel: &str,
    ) -> String {
        let n = self.json_type(t);
        // The receiver is evaluated before `names=`, once each.
        format!(
            "{{ let __jv = &({recv}); let __jc: bool = {camel}; let mut __o = ::std::string::String::new(); {MOD}::__json_enc_{n}(&mut __o, __jv, {loc}, __jc); ::ouro_rt::Str::from(__o) }}"
        )
    }

    /// The Rust `bool` for a `names=` value `e` (Rust of the expression):
    /// whether it is `Names.Camel`.
    pub(crate) fn json_camel_of(&self, e: &str) -> String {
        let id = self
            .typed
            .res
            .scopes
            .iter()
            .find_map(|s| s.json_names)
            .expect("`names=` was checked against `Names`");
        let name = &self.typed.types[id.0 as usize].name;
        let m = self.typed.res.type_module(id);
        let d = item_path(self.typed, m, &mangle("d", name));
        let case = mangle("c", "Camel");
        format!("::std::matches!(&*({e}).0, {d}::{case})")
    }

    /// `X.decode(text)`: a `Result` with the program's error type.
    /// `text` and `camel` are evaluated in the order given by `names_first`.
    pub(crate) fn json_decode_call(
        &mut self,
        t: &Type,
        text: &str,
        camel: &str,
        names_first: bool,
    ) -> String {
        let n = self.json_type(t);
        if !self.json_decoded.contains(&n) {
            self.json_decoded.push(n);
        }
        let (jt, jc) = (
            format!("let __jt = {text};"),
            format!("let __jc: bool = {camel};"),
        );
        let lets = if names_first {
            format!("{jc} {jt}")
        } else {
            format!("{jt} {jc}")
        };
        format!("{{ {lets} {MOD}::__json_decode_{n}(&__jt, __jc) }}")
    }

    /// The module with every function the program's calls need.
    pub(crate) fn emit_json(&mut self) {
        if self.json.is_empty() {
            return;
        }
        self.line("");
        self.line("pub(crate) mod __json {");
        self.indent += 1;
        let path = str_lit(&self.file.path);
        self.line(&format!("pub(crate) const __FILE: &str = {path};"));
        self.line("use ::ouro_rt::json as j;");
        let mut i = 0;
        while i < self.json.len() {
            let t = self.json[i].clone();
            let ty = rust_type(&t, self.typed);
            self.line("");
            self.line(&format!(
                "pub(crate) fn __json_enc_{i}(__out: &mut ::std::string::String, __v: &{ty}, __loc: &::ouro_rt::Loc, __camel: bool) {{"
            ));
            let body = self.enc_body(&t);
            self.line(&format!("    {body}"));
            self.line("}");
            self.line(&format!(
                "pub(crate) fn __json_dec_{i}(__v: &j::Value, __p: &mut j::Problems, __camel: bool) -> ::std::option::Option<{ty}> {{"
            ));
            let body = self.dec_body(&t);
            self.line(&format!("    {body}"));
            self.line("}");
            if self.json_decoded.contains(&i) {
                let ve = self.validation_error_parts();
                self.line(&format!(
                    "pub(crate) fn __json_decode_{i}(__text: &str, __camel: bool) -> ::std::result::Result<{ty}, crate::__Raised> {{"
                ));
                self.line("    let mut __p = j::Problems::new();");
                self.line("    let __r = match j::parse(__text) {");
                self.line("        ::std::result::Result::Err(__e) => { __p.not_json(&__e); ::std::option::Option::None }");
                self.line(&format!(
                    "        ::std::result::Result::Ok(__v) => __json_dec_{i}(&__v, &mut __p, __camel),"
                ));
                self.line("    };");
                self.line("    match __r {");
                self.line("        ::std::option::Option::Some(__x) if __p.is_empty() => ::std::result::Result::Ok(__x),");
                self.line("        _ => {");
                self.line("            let __ps: ::std::vec::Vec<_> = __p.into_vec().into_iter().map(|(__a, __b)| {");
                self.line(&format!("                {}", ve.problem));
                self.line("            }).collect();");
                self.line(&format!(
                    "            ::std::result::Result::Err(<{} as crate::__Error>::raise({}))",
                    ve.rust_type, ve.error
                ));
                self.line("        }");
                self.line("    }");
                self.line("}");
            }
            i += 1;
        }
        self.indent -= 1;
        self.line("}");
    }

    /// The pieces for building a `ValidationError` from `__ps` and a
    /// `Problem` from the strings `__a` and `__b`.
    pub(crate) fn validation_error_parts(&self) -> ErrorParts {
        let typed = self.typed;
        let err: DefId = typed
            .res
            .scopes
            .iter()
            .find_map(|s| s.json)
            .expect("a Json program has the json module");
        let m = typed.res.type_module(err);
        let problem = (0..typed.types.len())
            .map(|i| DefId(i as u32))
            .find(|&d| typed.types[d.0 as usize].name == "Problem" && typed.res.type_module(d) == m)
            .expect("the json module declares Problem");
        let name = typed.types[err.0 as usize].name.clone();
        let t = Type::Named(err, name.as_str().into(), Vec::new());
        let p = self.build(
            problem,
            &[
                "v_path: ::ouro_rt::Str::from(__a)".to_string(),
                "v_message: ::ouro_rt::Str::from(__b)".to_string(),
            ],
            &[],
        );
        let e = self.build(
            err,
            &[
                "v_problems: ::ouro_rt::List::from_vec(__ps)".to_string(),
                "v_status: 422".to_string(),
            ],
            &[],
        );
        ErrorParts {
            rust_type: rust_type(&t, typed),
            problem: p,
            error: e,
        }
    }
}

pub(crate) struct ErrorParts {
    pub(crate) rust_type: String,
    pub(crate) problem: String,
    pub(crate) error: String,
}

/// The call of generated function `prefix` for `t`.
pub(super) fn call_of(n: usize, prefix: &str) -> String {
    format!("{MOD}::__json_{prefix}_{n}")
}

/// The Rust `&str` expression for the wire name of field `name`: one
/// literal, or a pick between the camelCase and as-written spellings.
pub(super) fn wire(name: &str) -> String {
    let c = super::names::camel(name);
    if c == name {
        str_lit(name)
    } else {
        format!(
            "if __camel {{ {} }} else {{ {} }}",
            str_lit(&c),
            str_lit(name)
        )
    }
}
