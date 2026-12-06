//! `impl Gen` for dependencies: a `dependency` becomes a function (a lending
//! one through `lending_decl`), an app-scoped one also gets an accessor that
//! caches its value in a `thread_local!`, and a dependency name used as a
//! value becomes a `Dependency` holding its id. `web_dependencies` writes the
//! code that creates a handler's dependencies in plan order.
//!
//! Each lending dependency's closure holds the next creation, so cleanup runs
//! in reverse. The handler's response is kept in `__resp` (outside every
//! closure). A borrower returns `Err` when something raised, so a lender's
//! `yield` sees `Outcome.Failed`; a returned error record is an `Ok`.

use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{DefId, Type};

use super::check::{scope_of, DepScope};
use super::is_dependency;
use super::resolve::is_request;

/// The name of dependency `f`'s value in a handler.
pub(crate) fn dep_var(f: FuncId) -> String {
    format!("__d{}", f.0)
}

impl Gen<'_> {
    /// The function of a top-level form declaration `decl` that is `f`.
    pub(crate) fn dependency_decl(&mut self, decl: &Decl, f: FuncId) {
        self.func = f;
        self.decl(decl);
        if scope_of(decl) != Some(DepScope::App) {
            return;
        }
        let sig = self.typed.sigs[f.0 as usize]
            .clone()
            .expect("a checked dependency has a signature");
        let name = &decl.name.name;
        let at = self.loc(decl.span);
        let (cell, get) = (mangle("sd", name), mangle("cd", name));
        let t = rust_type(&sig.ret, self.typed);
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|p| format!("{}: {}", mangle("v", &p.name), rust_type(&p.ty, self.typed)))
            .collect();
        let args: Vec<String> = sig.params.iter().map(|p| mangle("v", &p.name)).collect();
        let set = mangle("sv", name);
        let call = format!("{}({})", mangle("f", name), args.join(", "));
        let call = if sig.raises.is_empty() {
            call
        } else {
            format!(
                "match {call} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(_) => ::ouro_rt::trap(\"the app-scoped dependency `{name}` raised while it was being created\", {at}) }}"
            )
        };
        self.line("thread_local! {");
        self.line(&format!(
            "    static {cell}: ::std::cell::OnceCell<{t}> = const {{ ::std::cell::OnceCell::new() }};"
        ));
        self.line("}");
        // Where `serve` reports a startup failure of this dependency.
        self.line("#[allow(dead_code)]");
        self.line(&format!(
            "pub(crate) fn {}() -> &'static ::ouro_rt::Loc {{ {at} }}",
            mangle("lc", name)
        ));
        // `serve` creates a lender's value and stores it here.
        self.line("#[allow(dead_code)]");
        self.line(&format!(
            "pub(crate) fn {set}(__value: {t}) {{ {cell}.with(|c| {{ let _ = c.set(__value); }}); }}"
        ));
        self.line(&format!(
            "pub(crate) fn {get}({}) -> {t} {{",
            params.join(", ")
        ));
        if sig.lends {
            self.line(&format!(
                "    {cell}.with(|c| c.get().cloned()).unwrap_or_else(|| ::ouro_rt::trap(\"the app-scoped `{name}` lends, so only `serve` can create it\", {at}))"
            ));
        } else {
            self.line(&format!(
                "    {cell}.with(|c| c.get_or_init(|| {call}).clone())"
            ));
        }
        self.line("}");
    }

    /// Whether `f` is a `dependency` declaration.
    pub(crate) fn is_dependency_func(&self, f: FuncId) -> bool {
        is_dependency(self.typed.res.func_decl(self.module, f))
    }

    /// A dependency's name used as a value: `Dependency(_id=<id>)`.
    pub(crate) fn dependency_ref(&self, f: FuncId) -> String {
        let m = self.typed.res.func_module(f);
        let id = self.typed.res.scopes[m]
            .dependency_type
            .expect("a module with a dependency imports `Dependency`");
        self.build(id, &[format!("{}: {}i64", mangle("v", "_id"), f.0)], &[])
    }

    /// The value of the compiler-set field `_site` of the `Router(...)` call
    /// at `span`: its number among the program's Router calls, found by where
    /// the call starts (a call and its callee name start together).
    pub(crate) fn router_site_number(&self, id: DefId, span: Span, field: &str) -> Option<usize> {
        if field != "_site" || self.typed.types[id.0 as usize].name != "Router" {
            return None;
        }
        self.typed
            .deps
            .sites
            .iter()
            .position(|s| s.span.file == span.file && s.span.start == span.start)
    }

    /// The plan's dependency that provides `ty`.
    pub(crate) fn provider_of(&self, plan: &[FuncId], ty: &Type) -> Option<FuncId> {
        plan.iter().copied().find(|&d| {
            self.typed.sigs[d.0 as usize]
                .as_ref()
                .is_some_and(|s| s.ret == *ty)
        })
    }

    /// The argument that passes `ty`: a plan dependency's value, or the
    /// request itself when nothing in the plan provides `Request`.
    pub(crate) fn dep_arg(&self, plan: &[FuncId], ty: &Type) -> String {
        match self.provider_of(plan, ty) {
            Some(from) => format!("{}.clone()", dep_var(from)),
            None => {
                assert!(is_request(self.typed, ty), "a resolved need has a provider");
                "__request.clone()".to_string()
            }
        }
    }

    /// Statements that create `plan`'s dependencies (variables `__d<id>`),
    /// run what `inner` writes, and leave the response in `__resp`. `inner`
    /// writes the statements of a closure returning the response; it keeps
    /// a raised error in `__fail` (see [`FAIL`]).
    pub(crate) fn web_dependencies(&mut self, plan: &[FuncId], inner: &mut dyn FnMut(&mut Self)) {
        let resp = "(i64, ::std::string::String)";
        self.line(
            "let mut __fail: ::std::option::Option<crate::__Raised> = ::std::option::Option::None;",
        );
        self.line(&format!(
            "let mut __resp: ::std::option::Option<{resp}> = ::std::option::Option::None;"
        ));
        self.line("let _ = (|| -> ::std::result::Result<(), crate::__Raised> {");
        self.indent += 1;
        let mut closes = 0;
        for &d in plan {
            let sig = self.typed.sigs[d.0 as usize]
                .clone()
                .expect("a checked dependency has a signature");
            let decl = self.typed.res.func_decl(self.module, d);
            let args: Vec<String> = sig
                .params
                .iter()
                .map(|p| self.dep_arg(plan, &p.ty))
                .collect();
            let var = dep_var(d);
            let name = &decl.name.name;
            let module = self.typed.res.func_module(d);
            if scope_of(decl) == Some(DepScope::App) {
                let path = item_path(self.typed, module, &mangle("cd", name));
                self.line(&format!("let {var} = {path}({});", args.join(", ")));
                continue;
            }
            let path = self.func_path(d);
            if sig.lends {
                let lent = rust_type(&sig.ret, self.typed);
                let sep = if args.is_empty() { "" } else { ", " };
                self.line(&format!(
                    "let __r{} = {path}({}{sep}&mut |{var}: {lent}| -> ::std::result::Result<(), crate::__Raised> {{",
                    d.0,
                    args.join(", ")
                ));
                self.indent += 1;
                closes += 1;
                continue;
            }
            let call = format!("{path}({})", args.join(", "));
            if sig.raises.is_empty() {
                self.line(&format!("let {var} = {call};"));
            } else {
                self.line(&format!(
                    "let {var} = match {call} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(__e) => {{ __resp = ::std::option::Option::Some(crate::__web::raised(&__e, __camel)); return ::std::result::Result::Err(__e); }} }};"
                ));
            }
        }
        // The handler.
        self.line(&format!("let __out: {resp} = (|| -> {resp} {{"));
        self.indent += 1;
        inner(self);
        self.indent -= 1;
        self.line("})();");
        self.line("match __fail.take() {");
        self.line("    ::std::option::Option::Some(__e) => { __resp = ::std::option::Option::Some(crate::__web::raised(&__e, __camel)); return ::std::result::Result::Err(__e); }");
        self.line(
            "    ::std::option::Option::None => { __resp = ::std::option::Option::Some(__out); }",
        );
        self.line("}");
        self.line("::std::result::Result::Ok(())");
        // Close each lender's closure, innermost first, then check its result.
        let lenders: Vec<FuncId> = plan
            .iter()
            .copied()
            .filter(|&d| {
                self.typed.sigs[d.0 as usize]
                    .as_ref()
                    .is_some_and(|s| s.lends)
                    && scope_of(self.typed.res.func_decl(self.module, d)) != Some(DepScope::App)
            })
            .collect();
        debug_assert_eq!(lenders.len(), closes);
        for d in lenders.into_iter().rev() {
            self.indent -= 1;
            self.line("});");
            self.line(&format!(
                "if let ::std::result::Result::Err(__e) = __r{} {{ if __resp.is_none() {{ __resp = ::std::option::Option::Some(crate::__web::raised(&__e, __camel)); }} return ::std::result::Result::Err(__e); }}",
                d.0
            ));
            self.line("::std::result::Result::Ok(())");
        }
        self.indent -= 1;
        self.line("})();");
        self.line("let __resp = __resp.expect(\"every path sets the response\");");
    }
}
