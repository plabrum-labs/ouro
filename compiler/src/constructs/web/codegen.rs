//! `impl Gen` for web forms. A `group` becomes a `Group` value (its path and
//! a route number) and, in its module, one `__route` function that matches
//! the method and the path after the prefix to its members. Each `detail` and
//! `action` becomes a handler (decode, `load`, `available`, `disabled`, the
//! body, the response) around the member's own function. `handle` finds the
//! group by prefix (`ouro_rt::web::find`) and calls `crate::__web::dispatch`.
//!
//! Every handler returns `(status, body text)`. A handler is made for each
//! (`Router(...)` call, member) pair: it decodes the request first (a 404 or
//! 422 creates nothing), then creates the member's dependencies in plan order
//! (`constructs/deps/codegen.rs`) and runs `load`, the settings and the body
//! inside them. `route__*` and `dispatch` pick the handler by the Router's
//! site number.

use crate::constructs::json::names::camel;
use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::info::FuncSig;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{DefId, Type};

use super::check::is_group;

/// What a handler is called with, and what it returns.
/// (`__request` is for guards and dependencies; a handler that has none ignores it.)
const HANDLER_PARAMS: &str = "__seg: &str, __body: &str, __camel: bool";
/// What a handler does when a raised error `__e` ends it: keep it for the
/// code that decides the `Outcome`, and stop.
pub(crate) const FAIL: &str =
    "{ __fail = ::std::option::Option::Some(__e); return (0, ::std::string::String::new()) }";
const RESPONSE: &str = "(i64, ::std::string::String)";
pub(super) const LOC: &str = "&::ouro_rt::Loc { file: __FILE, line: 0, col: 0 }";

/// A member of a group: a `detail` or an `action`.
struct Member {
    f: FuncId,
    word: String,
    /// `None` for the group's detail.
    name: Option<String>,
}

impl Gen<'_> {
    /// The index of the shipped `web` module, if the program has it.
    fn web_module(&self) -> Option<usize> {
        self.typed
            .res
            .modules
            .iter()
            .position(|m| m.name == "legacy_web")
    }

    /// A type declared in the `web` module.
    pub(super) fn web_type(&self, name: &str) -> DefId {
        let wm = self.web_module().expect("the web module is loaded");
        (0..self.typed.types.len())
            .map(|i| DefId(i as u32))
            .find(|&d| {
                self.typed.types[d.0 as usize].name == name && self.typed.res.type_module(d) == wm
            })
            .unwrap_or_else(|| panic!("web declares {name}"))
    }

    /// The Rust type of `web.Request`.
    fn request_type(&self) -> String {
        rust_type(&self.web_named("Request"), self.typed)
    }

    fn web_named(&self, name: &str) -> Type {
        Type::Named(self.web_type(name), name.into(), Vec::new())
    }

    /// Every `group` of the program, in `FuncId` order: a group's position is
    /// its route number.
    fn web_groups(&self) -> Vec<FuncId> {
        let module: &Module = self.module;
        let res = &self.typed.res;
        (0..res.func_locs.len())
            .map(|i| FuncId(i as u32))
            .filter(|&f| {
                let d = res.func_decl(module, f);
                is_group(d) && res.scopes[res.func_module(f)].forms.contains("group")
            })
            .collect()
    }

    /// The `detail` and `action` members of group `g`, in declaration order.
    fn web_members(&self, g: FuncId) -> Vec<Member> {
        let module: &Module = self.module;
        let res = &self.typed.res;
        let gname = &res.func_decl(module, g).name.name;
        let gmod = res.func_module(g);
        (0..res.func_locs.len())
            .map(|i| FuncId(i as u32))
            .filter_map(|f| {
                let d = res.func_decl(module, f);
                let form = d.form.as_ref()?;
                let word = form.word.name.as_str();
                if is_group(d)
                    || res.func_module(f) != gmod
                    || form.path.parts[0].name != *gname
                    || !(word == "detail" || word == "action" || word == "listing")
                {
                    return None;
                }
                Some(Member {
                    f,
                    word: word.to_string(),
                    name: form.path.parts.get(1).map(|p| p.name.clone()),
                })
            })
            .collect()
    }

    /// Whether `decl`'s first parameter is the object.
    fn has_object(decl: &Decl) -> bool {
        decl.params
            .iter()
            .flatten()
            .next()
            .is_some_and(|p| p.ty.is_none() && p.default.is_none())
    }

    fn web_fn_name(&self, prefix: &str, g: &str, m: &Member) -> String {
        let name = m.name.as_deref().unwrap_or("");
        mangle("w", &format!("{prefix}{}__{g}__{name}", m.word))
    }

    /// The Rust of `value`, a Rust expression, as `(status, text)`. `status`
    /// is the Rust of the status, `t` the (`Json`) type.
    pub(super) fn web_encode(&mut self, t: &Type, value: &str, status: &str) -> String {
        let stmts = self.enc(t, "(&__x)", 0);
        format!(
            "{{ let __x = {value}; let mut __o = ::std::string::String::new(); {{ let __out = &mut __o; let __loc = {LOC}; {stmts} }} ({status}, __o) }}"
        )
    }

    /// `(status, text)` for a returned value `r` of type `ret`: `None` is 204
    /// with no body, a record is 200, and the record in `E | None` is sent
    /// with its `status` when it has one.
    fn web_respond(&mut self, ret: &Type, r: &str) -> String {
        match ret {
            Type::None => format!("{{ let _ = {r}; (204, ::std::string::String::new()) }}"),
            Type::Optional(inner) if **inner != Type::None => {
                let status = if self.has_status_default(inner) {
                    "__s.0.v_status"
                } else {
                    "200"
                };
                let body = self.web_encode(inner, "__s.clone()", status);
                format!(
                    "match {r} {{ ::std::option::Option::None => (204, ::std::string::String::new()), ::std::option::Option::Some(__s) => {body} }}"
                )
            }
            t => self.web_encode(&t.clone(), r, "200"),
        }
    }

    /// Whether `t` is a record with an `int` field `status` that has a default.
    fn has_status_default(&self, t: &Type) -> bool {
        let Type::Named(id, _, _) = t else {
            return false;
        };
        self.typed.any_record(*id).is_some_and(|r| {
            r.fields
                .iter()
                .any(|f| f.name == "status" && f.ty == Type::Int && f.default.is_some())
        })
    }

    /// `(status, text)` for a value of the web library's own error record.
    fn web_refusal(&mut self, name: &str, status: i64, fields: &[String]) -> String {
        let id = self.web_type(name);
        let mut parts = vec![format!("v_status: {status}")];
        parts.extend(fields.iter().cloned());
        let value = self.build(id, &parts, &[]);
        let t = self.web_named(name);
        self.web_encode(&t, &value, &status.to_string())
    }

    // ----- group ---------------------------------------------------------------

    /// A `group`: its value, and the route function and handlers of its members.
    pub(crate) fn web_group(&mut self, decl: &Decl, g: FuncId) {
        let route = self
            .web_groups()
            .iter()
            .position(|&x| x == g)
            .expect("a group is in the list");
        let name = decl.name.name.clone();
        let group_ty = self.typed.sigs[g.0 as usize]
            .as_ref()
            .map(|s| s.ret.clone())
            .expect("a checked group has a type");
        let Type::Named(group_id, _, _) = group_ty else {
            panic!("a group is a `Group`")
        };
        // The value.
        self.func = g;
        self.targets.clear();
        let path = match self.typed.groups.get(&g).and_then(|i| i.path.clone()) {
            Some(p) => format!("::ouro_rt::Str::from({})", str_lit(&p)),
            None => {
                let e = decl
                    .params
                    .iter()
                    .flatten()
                    .find(|p| p.name.name == "path")
                    .and_then(|p| p.default.as_ref())
                    .expect("a checked group has a path");
                self.expr(e)
            }
        };
        let init = self.build(
            group_id,
            &[format!("v_path: {path}"), format!("v_route: {route}")],
            &[],
        );
        let t = rust_type(&self.web_named("Group"), self.typed);
        let (cell, get) = (mangle("s", &name), mangle("g", &name));
        self.line("thread_local! {");
        self.line(&format!(
            "    static {cell}: ::std::cell::OnceCell<{t}> = const {{ ::std::cell::OnceCell::new() }};"
        ));
        self.line("}");
        self.line(&format!("pub(crate) fn {get}() -> {t} {{"));
        self.line(&format!(
            "    {cell}.with(|c| c.get_or_init(|| {init}).clone())"
        ));
        self.line("}");
        // The members.
        let members = self.web_members(g);
        let mut arms: Vec<String> = Vec::new();
        for m in &members {
            self.line("");
            let (handler, sites) = self.web_member(decl, g, m);
            let object = Self::has_object(self.typed.res.func_decl(self.module, m.f));
            let (method, pattern) = match (&m.name, object) {
                (None, _) if m.word == "listing" => ("POST", "[\"query\"]".to_string()),
                (Some(n), _) if m.word == "listing" => {
                    ("POST", format!("[{}, \"query\"]", str_lit(n)))
                }
                (None, _) => ("GET", "[__id]".to_string()),
                (Some(n), true) => ("POST", format!("[__id, \"actions\", {}]", str_lit(n))),
                (Some(n), false) => ("POST", format!("[\"actions\", {}]", str_lit(n))),
            };
            let seg = if object || (m.name.is_none() && m.word == "detail") {
                "__id"
            } else {
                "\"\""
            };
            let mut by_site: Vec<String> = sites
                .iter()
                .map(|n| {
                    format!(
                        "{n} => ::std::option::Option::Some({handler}__s{n}({seg}, __body, __camel, __request)),"
                    )
                })
                .collect();
            by_site.push("_ => ::std::option::Option::None,".to_string());
            arms.push(format!(
                "(\"{method}\", {pattern}) => match __site {{ {} }},",
                by_site.join(" ")
            ));
        }
        self.line("");
        let route_fn = mangle("w", &format!("route__{name}"));
        self.line(&format!(
            "pub(crate) fn {route_fn}(__method: &str, __rest: &[&str], __body: &str, __camel: bool, __site: i64, __request: &{}) -> ::std::option::Option<{RESPONSE}> {{",
            self.request_type()
        ));
        self.line("    match (__method, __rest) {");
        for a in arms {
            self.line(&format!("        {a}"));
        }
        self.line("        _ => ::std::option::Option::None,");
        self.line("    }");
        self.line("}");
    }

    /// How many `Router(...)` calls the program has, at least one (the
    /// members of a program with none are planned under site 0).
    pub(super) fn web_site_count(&self) -> usize {
        self.typed.deps.sites.len().max(1)
    }

    /// The body function of one member, and a handler for each site that
    /// serves it. Returns the handler's name without the site, and the sites.
    fn web_member(&mut self, group: &Decl, g: FuncId, m: &Member) -> (String, Vec<usize>) {
        let module: &Module = self.module;
        let decl = self.typed.res.func_decl(module, m.f);
        let sig = self.typed.sigs[m.f.0 as usize]
            .clone()
            .expect("a checked form has a signature");
        let gname = group.name.name.clone();
        let body_fn = self.web_fn_name("body__", &gname, m);
        let handler = self.web_fn_name("", &gname, m);
        self.func = m.f;
        self.decl_named(decl, body_fn.clone(), None);
        let mut sites = Vec::new();
        for site in 0..self.web_site_count() {
            let Some(plan) = self.typed.deps.plans.get(&(site, m.f)).cloned() else {
                continue;
            };
            self.line("");
            self.func = m.f;
            let name = format!("{handler}__s{site}");
            let guards = self
                .typed
                .deps
                .guards
                .get(&(site, m.f))
                .cloned()
                .unwrap_or_default();
            self.web_handler(decl, g, m, &sig, &body_fn, &name, &plan, &guards);
            sites.push(site);
        }
        (handler, sites)
    }

    /// The handler of member `m` for one Router call, whose dependencies
    /// are `plan`.
    #[allow(clippy::too_many_arguments)]
    fn web_handler(
        &mut self,
        decl: &Decl,
        g: FuncId,
        m: &Member,
        sig: &FuncSig,
        body_fn: &str,
        name: &str,
        plan: &[FuncId],
        guards: &[FuncId],
    ) {
        let object = Self::has_object(decl);
        let skip = usize::from(object);
        let inputs: Vec<(String, Type)> = sig
            .params
            .iter()
            .skip(skip)
            .filter(|p| self.typed.is_json(&p.ty))
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let deps: Vec<(String, Type)> = sig
            .params
            .iter()
            .skip(skip)
            .filter(|p| !self.typed.is_json(&p.ty))
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        self.line(&format!(
            "pub(crate) fn {name}({HANDLER_PARAMS}, __request: &{}) -> {RESPONSE} {{",
            self.request_type()
        ));
        self.indent += 1;
        self.line("use ::ouro_rt::json as j;");
        self.line("let mut __pp = j::Problems::new();");
        self.line("let __p = &mut __pp;");
        let load = self.typed.groups.get(&g).and_then(|i| i.load.clone());
        if m.word == "listing" {
            self.web_listing_decode(&inputs);
        } else {
            // The id.
            if object {
                let (id_ty, _) = load.clone().expect("a checked object has a load");
                let int = self.typed.erase(&id_ty) == Type::Int;
                self.line(&format!(
                    "let __idv = ::ouro_rt::web::id_value({int}, __seg);"
                ));
                self.line("__p.push_field(\"id\");");
                let dec = self.dec(&id_ty, "(&__idv)", 0);
                self.line(&format!("let __id = {dec};"));
                self.line("__p.pop();");
            }
            self.web_inputs(&inputs, false);
            self.line("if !__p.is_empty() { return crate::__web::invalid(__pp, __camel); }");
            for (i, (name, _)) in inputs.iter().enumerate() {
                let v = mangle("v", name);
                self.line(&format!("let {v} = __in{i}.unwrap();"));
            }
        }
        let plan = plan.to_vec();
        self.web_dependencies(&plan, &mut |this: &mut Self| {
            // The dependency parameters.
            for (pname, ty) in &deps {
                let arg = this.dep_arg(&plan, ty);
                this.line(&format!("let {} = {arg};", mangle("v", pname)));
            }
            this.web_guards(&plan, guards);
            if m.word == "listing" {
                this.web_listing_run(body_fn, sig);
            } else {
                this.web_run(decl, g, m, sig, body_fn, &plan);
            }
        });
        self.line("__resp");
        self.indent -= 1;
        self.line("}");
    }

    /// The part of a detail's or action's handler that runs inside its
    /// dependencies: `load`, the settings, the body and the response.
    fn web_run(
        &mut self,
        decl: &Decl,
        g: FuncId,
        _m: &Member,
        sig: &FuncSig,
        body_fn: &str,
        plan: &[FuncId],
    ) {
        let module: &Module = self.module;
        // Load.
        if Self::has_object(decl) {
            let name = &sig.params[0].name;
            let load_expr = self
                .typed
                .res
                .func_decl(module, g)
                .params
                .iter()
                .flatten()
                .find(|p| p.name.name == "load")
                .and_then(|p| p.default.as_ref())
                .expect("a checked group has a load");
            let load_deps: Vec<Type> = self
                .typed
                .groups
                .get(&g)
                .map(|i| i.load_deps.clone())
                .unwrap_or_default();
            let mut args: Vec<String> = load_deps.iter().map(|t| self.dep_arg(plan, t)).collect();
            args.push("__id.clone().unwrap()".to_string());
            let func = self.func;
            self.func = g;
            self.targets.clear();
            let f = self.expr(load_expr);
            self.func = func;
            self.line(&format!("let __load = {f};"));
            self.line(&format!(
                "let {} = match (__load.0)({}) {{ ::std::result::Result::Ok(__o) => __o, ::std::result::Result::Err(__e) => {{ __fail = ::std::option::Option::Some(__e); return (0, ::std::string::String::new()) }} }};",
                mangle("v", name),
                args.join(", ")
            ));
        }
        // Settings.
        for p in decl.params.iter().flatten() {
            let Some(default) = &p.default else { continue };
            let (setting, ty) = match p.name.name.as_str() {
                "available" => ("available", "bool"),
                "disabled" => ("disabled", "::std::option::Option<::ouro_rt::Str>"),
                _ => continue,
            };
            self.targets.push(Some("'__setting".to_string()));
            let e = self.expr(default);
            self.targets.pop();
            self.line(&format!(
                "let __{setting}: ::std::result::Result<{ty}, crate::__Raised> = '__setting: {{ ::std::result::Result::Ok({e}) }};"
            ));
            if setting == "available" {
                let refusal = self.web_refusal("ActionUnavailable", 403, &[]);
                self.line(&format!(
                    "match __available {{ ::std::result::Result::Ok(true) => {{}} ::std::result::Result::Ok(false) => return {refusal}, ::std::result::Result::Err(__e) => {FAIL} }}"
                ));
            } else {
                let refusal =
                    self.web_refusal("ActionDisabled", 409, &["v_reason: __reason".to_string()]);
                self.line(&format!(
                    "match __disabled {{ ::std::result::Result::Ok(::std::option::Option::None) => {{}} ::std::result::Result::Ok(::std::option::Option::Some(__reason)) => return {refusal}, ::std::result::Result::Err(__e) => {FAIL} }}"
                ));
            }
        }
        // The body.
        let args: Vec<String> = sig.params.iter().map(Self::web_arg).collect();
        let call = format!("{body_fn}({})", args.join(", "));
        let result = if sig.raises.is_empty() {
            call
        } else {
            format!(
                "match {call} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(__e) => {FAIL} }}"
            )
        };
        let respond = self.web_respond(&sig.ret, &format!("({result})"));
        self.line(&respond);
    }

    /// What the body function is called with for parameter `p`: a clone of
    /// the local that holds it (decoded, loaded, or a dependency's value).
    fn web_arg(p: &crate::pipeline::sema::info::ParamSig) -> String {
        format!("{}.clone()", mangle("v", &p.name))
    }

    /// Statements that decode the request body into `__in0`, `__in1`, ...
    /// (each an `Option` of the parameter). One input is the whole body; two
    /// or more are fields of an object, named by their parameters.
    fn web_inputs(&mut self, inputs: &[(String, Type)], listing: bool) {
        if inputs.is_empty() && !listing {
            return;
        }
        if listing {
            self.line("let __body = if __body.trim().is_empty() { \"{}\" } else { __body };");
        }
        self.line("let __bv = match j::parse(__body) { ::std::result::Result::Ok(__v) => ::std::option::Option::Some(__v), ::std::result::Result::Err(__e) => { __p.not_json(&__e); ::std::option::Option::None } };");
        if let ([(_, ty)], false) = (inputs, listing) {
            let dec = self.dec(ty, "__bv0", 0);
            self.line(&format!(
                "let __in0 = match &__bv {{ ::std::option::Option::Some(__bv0) => {dec}, ::std::option::Option::None => ::std::option::Option::None }};"
            ));
            return;
        }
        let wire = |n: &str| {
            let c = camel(n);
            if c == n {
                str_lit(n)
            } else {
                format!("if __camel {{ {} }} else {{ {} }}", str_lit(&c), str_lit(n))
            }
        };
        for i in 0..inputs.len() {
            self.line(&format!("let mut __in{i} = ::std::option::Option::None;"));
        }
        self.line("if let ::std::option::Option::Some(__bv0) = &__bv {");
        self.line("    if let ::std::option::Option::Some(__f) = j::expect_object(__bv0, __p) {");
        let mut known: Vec<String> = inputs.iter().map(|(n, _)| wire(n)).collect();
        let sorts = if listing { self.web_sort_names() } else { None };
        if listing {
            known.push("\"limit\"".to_string());
            known.push("\"offset\"".to_string());
            known.push("\"search\"".to_string());
            known.push("\"filters\"".to_string());
            if sorts.is_some() {
                known.push("\"sorts\"".to_string());
            }
        }
        self.line(&format!(
            "        j::reject_unknown(__f, &[{}], __p);",
            known.join(", ")
        ));
        for (i, (name, ty)) in inputs.iter().enumerate() {
            let w = wire(name);
            let dec = self.dec(ty, "__fv", 0);
            let missing = if matches!(ty, Type::Optional(_)) {
                format!("__in{i} = ::std::option::Option::Some(::std::option::Option::None);")
            } else {
                format!("__p.missing({w});")
            };
            self.line(&format!(
                "        match j::field(__f, {w}) {{ ::std::option::Option::Some(__fv) => {{ __p.push_field({w}); __in{i} = {dec}; __p.pop(); }} ::std::option::Option::None => {{ {missing} }} }}"
            ));
        }
        if listing {
            self.line("        let mut __limit = ::std::option::Option::Some(25i64);");
            self.line("        let mut __offset = ::std::option::Option::Some(0i64);");
            for (name, lo, hi, msg) in [
                ("limit", "1", "200", "must be between 1 and 200"),
                ("offset", "0", "i64::MAX", "must be 0 or more"),
            ] {
                self.line(&format!(
                    "        if let ::std::option::Option::Some(__fv) = j::field(__f, \"{name}\") {{ __p.push_field(\"{name}\"); __{name} = j::decode_int(__fv, __p); if let ::std::option::Option::Some(__n) = __{name} {{ if !({lo}..={hi}).contains(&__n) {{ __p.add(\"{msg}\"); __{name} = ::std::option::Option::None; }} }} __p.pop(); }}"
                ));
            }
            if let Some(names) = &sorts {
                let allowed: Vec<String> = names.iter().map(|n| str_lit(n)).collect();
                self.line(&format!(
                    "        if let ::std::option::Option::Some(__fv) = j::field(__f, \"sorts\") {{ __p.push_field(\"sorts\"); if let ::std::option::Option::Some(__s) = ::ouro_rt::web::decode_sorts(__fv, &[{}], __camel, __p) {{ __sorts = __s; }} __p.pop(); }}",
                    allowed.join(", ")
                ));
            }
            if self.web_search_names().is_some_and(|n| !n.is_empty()) {
                self.line("        if let ::std::option::Option::Some(__fv) = j::field(__f, \"search\") { __p.push_field(\"search\"); __search = ::ouro_rt::web::decode_search(__fv, __p); __p.pop(); }");
            } else {
                self.line("        if let ::std::option::Option::Some(__fv) = j::field(__f, \"search\") { if !matches!(__fv, j::Value::Null) { __p.push_field(\"search\"); __p.add(\"this listing has no search columns\"); __p.pop(); } }");
            }
            if self.web_has_filters() {
                self.line("        if let ::std::option::Option::Some(__fv) = j::field(__f, \"filters\") { if !matches!(__fv, j::Value::Null) { __p.push_field(\"filters\"); if let ::std::option::Option::Some(__x) = ::ouro_rt::web::decode_filters(__fv, __fcols, __camel, __p) { __filters = __x; } __p.pop(); } }");
            } else {
                self.line("        if let ::std::option::Option::Some(__fv) = j::field(__f, \"filters\") { if !matches!(__fv, j::Value::Null) { __p.push_field(\"filters\"); __p.add(\"this listing has no filter columns\"); __p.pop(); } }");
            }
            self.line("        __limits = (__limit, __offset);");
        }
        self.line("    }");
        self.line("}");
    }

    /// A listing's handler up to the dependencies: decode `limit`, `offset`
    /// and the inputs.
    fn web_listing_decode(&mut self, inputs: &[(String, Type)]) {
        self.line("let mut __limits: (::std::option::Option<i64>, ::std::option::Option<i64>) = (::std::option::Option::None, ::std::option::Option::None);");
        self.line("let mut __sorts: ::std::vec::Vec<(usize, bool)> = ::std::vec::Vec::new();");
        self.line("let mut __search: ::std::option::Option<::std::string::String> = ::std::option::Option::None;");
        self.line("let mut __filters: ::std::vec::Vec<(usize, ::ouro_rt::web::Filter)> = ::std::vec::Vec::new();");
        let table = self.web_filter_table();
        self.line(&table);
        self.web_inputs(inputs, true);
        self.line("if !__p.is_empty() { return crate::__web::invalid(__pp, __camel); }");
        self.line("let (__limit, __offset) = (__limits.0.unwrap(), __limits.1.unwrap());");
        for (i, (name, _)) in inputs.iter().enumerate() {
            self.line(&format!("let {} = __in{i}.unwrap();", mangle("v", name)));
        }
    }

    /// A listing's handler inside its dependencies: run the body and answer
    /// with one `Page`.
    fn web_listing_run(&mut self, body_fn: &str, sig: &FuncSig) {
        let args: Vec<String> = sig.params.iter().map(Self::web_arg).collect();
        let call = format!("{body_fn}({})", args.join(", "));
        let result = if sig.raises.is_empty() {
            call
        } else {
            format!(
                "match {call} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(__e) => {FAIL} }}"
            )
        };
        if let Some(source) = self.typed.listing_sources.get(&self.func).cloned() {
            self.web_listing_query(&result, &source);
            return;
        }
        self.line(&format!("let __all = {result};"));
        self.line("let __all = ::ouro_rt::List::as_slice(&__all);");
        self.line("let __total = __all.len();");
        self.line("let __start = (__offset as usize).min(__total);");
        self.line("let __end = __start.saturating_add(__limit as usize).min(__total);");
        self.line("let __page = __all[__start..__end].to_vec();");
        self.line("let __more = __end < __total;");
        let Type::List(item) = &sig.ret else {
            panic!("a listing returns a list")
        };
        self.web_page_response(
            item,
            "::ouro_rt::List::from_vec(__page)",
            "__total as i64",
            "__more",
        );
    }

    // ----- handle --------------------------------------------------------------

    /// The body of `handle`, which the compiler writes.
    pub(crate) fn web_handle(&mut self, decl: &Decl) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked function has a signature");
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|p| format!("{}: {}", mangle("v", &p.name), rust_type(&p.ty, self.typed)))
            .collect();
        let (router, request) = (
            mangle("v", &sig.params[0].name),
            mangle("v", &sig.params[1].name),
        );
        let camel = self.json_camel_of("__n");
        let response = self.web_type("Response");
        let build = self.build(
            response,
            &[
                "v_status: __status".to_string(),
                "v_body: ::ouro_rt::Str::from(__text)".to_string(),
            ],
            &[],
        );
        let ret = rust_type(&sig.ret, self.typed);
        self.line(&format!(
            "pub(crate) fn {}({}) -> {ret} {{",
            mangle("f", &decl.name.name),
            params.join(", ")
        ));
        let lines = [
            format!("let __camel: bool = match ({router}.0.v_names).clone() {{ ::std::option::Option::Some(__n) => {camel}, ::std::option::Option::None => false }};"),
            format!("let __site: i64 = {router}.0.{};", mangle("v", "_site")),
            format!("let __method = {request}.0.v_method.to_ascii_uppercase();"),
            format!("let __groups = ::ouro_rt::List::as_slice(&{router}.0.v_groups);"),
            "let __prefixes: ::std::vec::Vec<&str> = __groups.iter().map(|g| &*g.0.v_path).collect();".to_string(),
            format!("let (__status, __text): (i64, ::std::string::String) = match ::ouro_rt::web::find(&__prefixes, &{request}.0.v_path) {{"),
            "    ::std::option::Option::Some((__i, __segs)) => {".to_string(),
            "        let __rest: ::std::vec::Vec<&str> = __segs.iter().map(|s| s.as_str()).collect();".to_string(),
            format!("        match crate::__web::dispatch(__groups[__i].0.v_route, &__method, &__rest, &{request}.0.v_body, __camel, __site, &{request}) {{ ::std::option::Option::Some(__r) => __r, ::std::option::Option::None => (404, ::std::string::String::new()) }}"),
            "    }".to_string(),
            "    ::std::option::Option::None => (404, ::std::string::String::new()),".to_string(),
            "};".to_string(),
            build,
        ];
        for l in lines {
            self.line(&format!("    {l}"));
        }
        self.line("}");
    }

    // ----- the shared module -----------------------------------------------------

    /// `crate::__web`: dispatch to a group by route number, and the responses
    /// every handler shares (a request that doesn't decode, a raised error).
    pub(crate) fn emit_web(&mut self) {
        if self.web_module().is_none() {
            return;
        }
        let groups = self.web_groups();
        let typed = self.typed;
        self.line("");
        self.line("pub(crate) mod __web {");
        self.indent += 1;
        self.line("pub(crate) const __FILE: &str = \"web\";");
        self.line(&format!(
            "pub(crate) fn dispatch(__route: i64, __method: &str, __rest: &[&str], __body: &str, __camel: bool, __site: i64, __request: &{}) -> ::std::option::Option<{RESPONSE}> {{",
            self.request_type()
        ));
        self.line("    match __route {");
        for (i, &g) in groups.iter().enumerate() {
            let name = &typed.res.func_decl(self.module, g).name.name;
            let f = item_path(
                typed,
                typed.res.func_module(g),
                &mangle("w", &format!("route__{name}")),
            );
            self.line(&format!(
                "        {i} => {f}(__method, __rest, __body, __camel, __site, __request),"
            ));
        }
        self.line("        _ => ::std::option::Option::None,");
        self.line("    }");
        self.line("}");
        // A request that doesn't decode: 422 with the `ValidationError`.
        let ve = self.validation_error_parts();
        let ve_ty = {
            let err = typed
                .res
                .scopes
                .iter()
                .find_map(|s| s.json)
                .expect("a Json program has the json module");
            let name = typed.types[err.0 as usize].name.clone();
            Type::Named(err, name.as_str().into(), Vec::new())
        };
        let n = self.json_type(&ve_ty);
        self.line(&format!(
            "pub(crate) fn invalid(__p: ::ouro_rt::json::Problems, __camel: bool) -> {RESPONSE} {{"
        ));
        self.line(
            "    let __ps: ::std::vec::Vec<_> = __p.into_vec().into_iter().map(|(__a, __b)| {",
        );
        self.line(&format!("        {}", ve.problem));
        self.line("    }).collect();");
        self.line(&format!("    let __e = {};", ve.error));
        self.line("    let mut __o = ::std::string::String::new();");
        self.line(&format!(
            "    crate::__json::__json_enc_{n}(&mut __o, &__e, {LOC}, __camel);"
        ));
        self.line("    (422, __o)");
        self.line("}");
        // A raised error: its status and its JSON.
        self.line(&format!(
            "pub(crate) fn raised(__e: &crate::__Raised, __camel: bool) -> {RESPONSE} {{"
        ));
        self.line("    match __e {");
        for (k, t) in typed.error_types.iter().enumerate() {
            if !t.is_closed() || !typed.is_json(t) || !self.has_status_default(t) {
                continue;
            }
            let n = self.json_type(t);
            self.line(&format!(
                "        crate::__Raised::E{k}(__x) => {{ let mut __o = ::std::string::String::new(); crate::__json::__json_enc_{n}(&mut __o, __x, {LOC}, __camel); (__x.0.v_status, __o) }}"
            ));
        }
        self.line("        #[allow(unreachable_patterns)]");
        self.line("        _ => (500, ::std::string::String::new()),");
        self.line("    }");
        self.line("}");
        self.emit_serve_sites();
        self.indent -= 1;
        self.line("}");
    }
}
