//! `serve`: the body the compiler writes for `serve(router, port)` and the
//! `crate::__web::serve_<N>` functions it calls, one per `Router(...)` call.
//!
//! `serve_<N>` creates every app-scoped dependency of site N's plans in order
//! of first appearance. A lender becomes a nested closure (as in
//! `web_dependencies`); each value is stored with `sv_<name>`. The innermost
//! closure runs `ouro_rt::server::serve`, so cleanup runs in reverse when the
//! server returns. If a dependency raises at startup, the closures unwind (each
//! lender's `yield` sees `Outcome.Failed`) and then the program traps at that
//! dependency's declaration, before anything listens.

use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::FuncId;

use crate::constructs::deps::check::{scope_of, DepScope};
use crate::constructs::deps::codegen::dep_var;

impl Gen<'_> {
    /// The body of `serve`, which the compiler writes.
    pub(crate) fn web_serve(&mut self, decl: &Decl) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked function has a signature");
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|p| format!("{}: {}", mangle("v", &p.name), rust_type(&p.ty, self.typed)))
            .collect();
        let (router, port) = (
            mangle("v", &sig.params[0].name),
            mangle("v", &sig.params[1].name),
        );
        let request = self.web_type("Request");
        let response_ok = "(::std::primitive::u16::try_from(__r.0.v_status).unwrap_or(500), __r.0.v_body.to_string())";
        let build = self.build(
            request,
            &[
                "v_method: ::ouro_rt::Str::from(__m)".to_string(),
                "v_path: ::ouro_rt::Str::from(__p)".to_string(),
                "v_body: ::ouro_rt::Str::from(__b)".to_string(),
                "v_headers: ::ouro_rt::List::from_vec(__h.iter().map(|(__k, __v)| (::ouro_rt::Str::from(__k.as_str()), ::ouro_rt::Str::from(__v.as_str()))).collect())".to_string(),
            ],
            &[],
        );
        let ret = rust_type(&sig.ret, self.typed);
        let loc = self.loc(decl.name.span);
        self.line(&format!(
            "pub(crate) fn {}({}) -> {ret} {{",
            mangle("f", &decl.name.name),
            params.join(", ")
        ));
        let lines = [
            format!("let __site: i64 = {router}.0.{};", mangle("v", "_site")),
            format!("let mut __handler = |__m: &str, __p: &str, __h: &[(::std::string::String, ::std::string::String)], __b: &str| -> (u16, ::std::string::String) {{ let __req = {build}; let __r = {}({router}.clone(), __req); {response_ok} }};", mangle("f", "handle")),
            "match __site {".to_string(),
        ];
        for l in lines {
            self.line(&format!("    {l}"));
        }
        for n in 0..self.web_site_count() {
            self.line(&format!(
                "        {n} => crate::__web::serve_{n}({port}, {loc}, &mut __handler),"
            ));
        }
        self.line("        _ => unreachable!(\"a Router has a site number\"),");
        self.line("    }");
        self.line("}");
    }

    /// The app-scoped dependencies of site `site`'s plans, in order of first
    /// appearance.
    fn app_deps(&self, site: usize) -> Vec<FuncId> {
        let mut keys: Vec<_> = self
            .typed
            .deps
            .plans
            .keys()
            .filter(|k| k.0 == site)
            .copied()
            .collect();
        keys.sort_by_key(|k| k.1 .0);
        let mut out: Vec<FuncId> = Vec::new();
        for k in keys {
            for &d in &self.typed.deps.plans[&k] {
                let decl = self.typed.res.func_decl(self.module, d);
                if scope_of(decl) == Some(DepScope::App) && !out.contains(&d) {
                    out.push(d);
                }
            }
        }
        out
    }

    /// `serve_<N>` for every site, inside `crate::__web`.
    pub(crate) fn emit_serve_sites(&mut self) {
        if !self.serve_is_loaded() {
            return;
        }
        for site in 0..self.web_site_count() {
            self.emit_serve_site(site);
        }
    }

    /// Whether the program's `web` module has `serve` (it always does when
    /// the library is the shipped one).
    fn serve_is_loaded(&self) -> bool {
        self.typed
            .res
            .modules
            .iter()
            .any(|m| m.name == "web" && m.library)
    }

    fn emit_serve_site(&mut self, site: usize) {
        let deps = self.app_deps(site);
        let handler = "::ouro_rt::server::Handler<'_>";
        self.line("");
        self.line("#[allow(unused_mut)]");
        self.line(&format!(
            "pub(crate) fn serve_{site}(__port: i64, __loc: &::ouro_rt::Loc, __handler: &mut {handler}) {{"
        ));
        self.indent += 1;
        self.line("let mut __startup: ::std::option::Option<(&'static str, &'static ::ouro_rt::Loc)> = ::std::option::Option::None;");
        self.line("let _ = (|| -> ::std::result::Result<(), crate::__Raised> {");
        self.indent += 1;
        let mut lenders: Vec<FuncId> = Vec::new();
        for &d in &deps {
            let sig = self.typed.sigs[d.0 as usize]
                .clone()
                .expect("a checked dependency has a signature");
            let decl = self.typed.res.func_decl(self.module, d);
            let name = decl.name.name.clone();
            let module = self.typed.res.func_module(d);
            let args: Vec<String> = sig
                .params
                .iter()
                .map(|p| self.dep_arg(&deps, &p.ty))
                .collect();
            let var = dep_var(d);
            let set = item_path(self.typed, module, &mangle("sv", &name));
            let at = format!("{}()", item_path(self.typed, module, &mangle("lc", &name)));
            let path = self.func_path(d);
            let fail = format!(
                "{{ __startup = ::std::option::Option::Some((\"{name}\", {at})); return ::std::result::Result::Err(__e); }}"
            );
            if sig.lends {
                let lent = rust_type(&sig.ret, self.typed);
                let sep = if args.is_empty() { "" } else { ", " };
                self.line(&format!(
                    "let __r{} = {path}({}{sep}&mut |{var}: {lent}| -> ::std::result::Result<(), crate::__Raised> {{",
                    d.0,
                    args.join(", ")
                ));
                self.indent += 1;
                self.line(&format!("{set}({var}.clone());"));
                lenders.push(d);
                continue;
            }
            let call = format!("{path}({})", args.join(", "));
            if sig.raises.is_empty() {
                self.line(&format!("let {var} = {call};"));
            } else {
                self.line(&format!(
                    "let {var} = match {call} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(__e) => {fail} }};"
                ));
            }
            self.line(&format!("{set}({var}.clone());"));
        }
        self.line("::ouro_rt::server::serve(__port, __loc, &mut *__handler);");
        self.line("::std::result::Result::Ok(())");
        for d in lenders.into_iter().rev() {
            let decl = self.typed.res.func_decl(self.module, d);
            let name = decl.name.name.clone();
            let module = self.typed.res.func_module(d);
            let at = format!("{}()", item_path(self.typed, module, &mangle("lc", &name)));
            self.indent -= 1;
            self.line("});");
            self.line(&format!(
                "if let ::std::result::Result::Err(__e) = __r{} {{ if __startup.is_none() {{ __startup = ::std::option::Option::Some((\"{name}\", {at})); }} return ::std::result::Result::Err(__e); }}",
                d.0
            ));
            self.line("::std::result::Result::Ok(())");
        }
        self.indent -= 1;
        self.line("})();");
        self.line("if let ::std::option::Option::Some((__name, __at)) = __startup {");
        self.line(
            "    ::ouro_rt::trap(&format!(\"the app-scoped dependency `{__name}` raised\"), __at);",
        );
        self.line("}");
        self.indent -= 1;
        self.line("}");
    }
}
