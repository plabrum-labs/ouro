use crate::pipeline::codegen::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// A contract: a struct of constants and function pointers, one per
    /// hook, each taking the struct itself first. A default hook is a
    /// generic function `k_C__hook` that implementations point at unless
    /// they override it.
    pub(crate) fn contract_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let info = typed.contract(id).expect("a contract");
        let name = &typed.types[id.0 as usize].name;
        let params = &typed.types[id.0 as usize].params;
        let gen = generic_params(params, false, typed);
        let c = mangle("c", name);
        self.line("#[derive(Clone)]");
        self.line(&format!("pub(crate) struct {c}{gen} {{"));
        for k in &info.consts {
            let line = format!(
                "    pub(crate) {}: {},",
                mangle("v", &k.name),
                rust_type(&k.ty, typed)
            );
            self.line(&line);
        }
        for h in &info.hooks {
            let sig = typed.sigs[h.func.0 as usize]
                .as_ref()
                .expect("a checked hook has a signature");
            let mut args = vec![format!("&{c}{gen}")];
            args.extend(sig.params.iter().map(|p| rust_type(&p.ty, typed)));
            let ret = rust_type(&sig.ret, typed);
            let ret = if sig.raises.is_empty() {
                ret
            } else {
                format!("::std::result::Result<{ret}, crate::__Raised>")
            };
            let line = format!(
                "    pub(crate) {}: fn({}) -> {},",
                mangle("w", &h.name),
                args.join(", "),
                ret
            );
            self.line(&line);
        }
        for k in phantom_params(id, typed) {
            let t = mangle("t", &params[k].name);
            self.line(&format!(
                "    pub(crate) __ph{k}: ::std::marker::PhantomData<fn() -> {t}>,"
            ));
        }
        self.line("}");
        self.line(&format!("impl{gen} ::ouro_rt::Nullable for {c}{gen} {{}}"));
        for h in &info.hooks {
            if h.required {
                continue;
            }
            self.line("");
            self.func = h.func;
            let decl = typed.res.func_parts(self.tree, h.func);
            let fname = mangle("k", &format!("{name}.{}", h.name));
            self.decl_named(decl, fname, Some(format!("&{c}{gen}")));
        }
    }

    pub(crate) fn contract_trait(&self, id: DefId) -> String {
        let name = &self.typed.types[id.0 as usize].name;
        let m = self.typed.res.type_module(id);
        item_path(self.typed, m, &mangle("k", name))
    }

    pub(crate) fn trait_sig(
        &self,
        cid: DefId,
        h: &crate::pipeline::sema::info::HookInfo,
        cmap: &[(crate::pipeline::sema::types::TypeParamId, Type)],
    ) -> String {
        let typed = self.typed;
        let sig = typed.sigs[h.func.0 as usize]
            .as_ref()
            .expect("a checked hook has a signature");
        let me = Type::Param(
            crate::pipeline::sema::types::TypeParamId(u32::MAX),
            "__Self".into(),
        );
        let ty = |t: &Type| {
            rust_type(&t.subst(cmap).replace_named(cid, &me), typed).replace("t___Self", "Self")
        };
        let selfish = sig.params.first().is_some_and(|p| p.name == "self");
        let params: Vec<String> = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let t = if i == 0 && selfish {
                    "Self".to_string()
                } else {
                    ty(&p.ty)
                };
                format!("{}: {t}", mangle("v", &p.name))
            })
            .collect();
        let ret = ty(&sig.ret);
        let ret = if sig.raises.is_empty() {
            ret
        } else {
            format!("::std::result::Result<{ret}, crate::__Raised>")
        };
        let mut params = params;
        if typed.is_loc_hook(cid, &h.name) {
            params.push("__loc: &::ouro_rt::Loc".into());
        }
        format!(
            "fn {}({}) -> {ret}",
            mangle("f", &h.name),
            params.join(", ")
        )
    }

    /// A hook's type for implementer `me`: as the implementer's own method
    /// has it (members sorted), and as the trait lays it out (members in the
    /// contract's order, `Self` in place).
    pub(crate) fn hook_layouts(
        &self,
        cid: DefId,
        t: &Type,
        cmap: &[(crate::pipeline::sema::types::TypeParamId, Type)],
        me: &Type,
    ) -> (Type, Type) {
        let slot = crate::pipeline::sema::types::TypeParamId(u32::MAX);
        let holder = Type::Param(slot, "__Self".into());
        let t = t.subst(cmap);
        let layout = generic_subst(&t.replace_named(cid, &holder), &[(slot, me.clone())]);
        (t.replace_named(cid, me), layout)
    }

    /// A contract for types: a trait with one associated function per hook.
    pub(crate) fn type_contract_trait(&mut self, id: DefId) {
        let typed = self.typed;
        let info = typed.contract(id).expect("a contract");
        let name = &typed.types[id.0 as usize].name;
        let gen = generic_params(&typed.types[id.0 as usize].params, false, typed);
        self.line(&format!(
            "pub(crate) trait {}{gen}: Sized {{",
            mangle("k", name)
        ));
        for h in &info.hooks {
            let sig = self.trait_sig(id, h, &[]);
            self.line(&format!("    {sig};"));
        }
        self.line("}");
        if typed.res.known(Known::Display) == Some(id) {
            let tr = self.contract_trait(id);
            self.line(&format!(
                "impl<T: {tr}> {tr} for Option<T> {{ fn f_display(v_self: Self) -> ::ouro_rt::Str {{ match v_self {{ Some(x) => <T as {tr}>::f_display(x), None => ::ouro_rt::Str::from(\"None\") }} }} }}"
            ));
        }
    }

    /// `impl Trait for Record`, forwarding each hook to the record's method.
    pub(crate) fn type_contract_impls(
        &mut self,
        id: DefId,
        rec: &str,
        (params, eq_params): (&str, &str),
        args: &str,
        erased: Option<&str>,
    ) {
        let typed = self.typed;
        let decl = typed.res.type_parts(self.tree, id);
        for target in crate::pipeline::tree::implemented(decl) {
            let Some(name) = crate::pipeline::tree::type_name(target) else {
                continue;
            };
            let Some(cid) = typed.res.type_named(target.span().file, name) else {
                continue;
            };
            let cdecl = typed.res.type_node(self.tree, cid);
            if !crate::constructs::macros::unroll::is_type_contract(cdecl) {
                continue;
            }
            if typed.wrapped_base(id).is_some()
                && typed.res.library_item("json", "Json") == Some(cid)
            {
                continue;
            }
            if typed.delegates(self.tree, id, cid) {
                continue;
            }
            let info = typed.contract(cid).expect("a contract");
            let params = if name == "Eq" { eq_params } else { params };
            let cargs = typed
                .type_impls
                .get(&id)
                .and_then(|is| is.iter().find(|(c, _)| *c == cid))
                .map(|(_, a)| a.clone())
                .unwrap_or_default();
            let cmap = typed.types[cid.0 as usize].instance(&cargs);
            let for_ty = erased.map_or_else(|| format!("{rec}{args}"), str::to_string);
            self.line(&format!(
                "impl{params} {}{} for {for_ty} {{",
                self.contract_trait(cid),
                generics(&cargs, typed)
            ));
            let me = Type::Named(
                id,
                typed.types[id.0 as usize].name.as_str().into(),
                typed.types[id.0 as usize]
                    .params
                    .iter()
                    .map(|p| Type::Param(p.id, p.name.as_str().into()))
                    .collect(),
            );
            for h in &info.hooks {
                let sig = self.trait_sig(cid, h, &cmap);
                let sigp = typed.sigs[h.func.0 as usize].as_ref().expect("a signature");
                let selfish = sigp.params.first().is_some_and(|p| p.name == "self");
                let call: Vec<String> = sigp
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let v = mangle("v", &p.name);
                        if i == 0 && selfish {
                            return v;
                        }
                        let (normal, layout) = self.hook_layouts(cid, &p.ty, &cmap, &me);
                        relayout(v, &layout, &normal)
                    })
                    .collect();
                let (normal, layout) = self.hook_layouts(cid, &sigp.ret, &cmap, &me);
                let on = if erased.is_some() {
                    format!("{rec}{args}")
                } else {
                    "Self".to_string()
                };
                let mut call = call;
                let forwards_loc = typed
                    .member_func(id, &h.name)
                    .is_some_and(|f| self.needs_loc(f));
                if forwards_loc {
                    call.push("__loc".into());
                }
                let call = relayout_result(
                    format!("<{on}>::{}({})", mangle("f", &h.name), call.join(", ")),
                    !sigp.raises.is_empty(),
                    &normal,
                    &layout,
                );
                self.line(&format!("    {sig} {{ {call} }}"));
            }
            self.line("}");
        }
    }

    /// `print`, `str()` and f-strings show a type that implements `Display`
    /// through the runtime's `Show` trait, calling its `display`.
    pub(crate) fn show_impl(&mut self, id: DefId, rec: &str, params: &str, args: &str) {
        let typed = self.typed;
        let Some(display) = typed
            .res
            .known(crate::pipeline::sema::known::Known::Display)
        else {
            return;
        };
        if !typed
            .type_impls
            .get(&id)
            .is_some_and(|cs| cs.iter().any(|(c, _)| *c == display))
        {
            return;
        }
        self.line(&format!(
            "impl{params} ::ouro_rt::Show for {rec}{args} {{ fn show(&self, out: &mut ::std::string::String) {{ out.push_str(&<Self>::{}(self.clone())) }} }}",
            mangle("f", "display")
        ));
    }

    /// `<`, `sorted` and `max` on a record or enum that implements `Ord` call
    /// its `compare`: `PartialOrd` and the runtime's `Key`, plus a `PartialEq`
    /// through `compare` when the type doesn't implement `Eq`.
    pub(crate) fn ord_impls(&mut self, id: DefId, rec: &str, params: &str, args: &str, eq: bool) {
        let typed = self.typed;
        let Some(ord) = typed.res.known(Known::Ord) else {
            return;
        };
        if !typed
            .type_impls
            .get(&id)
            .is_some_and(|cs| cs.iter().any(|(c, _)| *c == ord))
        {
            return;
        }
        let f = typed
            .member_func(id, "compare")
            .expect("a checked `Ord` has `compare`");
        let loc = if self.needs_loc(f) {
            let at = typed.res.func_parts(self.tree, f).name().span();
            format!(", {}", self.loc(at))
        } else {
            String::new()
        };
        let cmp = format!(
            "<Self>::{}(self.clone(), other.clone(){loc}).cmp(&0)",
            mangle("f", "compare")
        );
        if !eq {
            self.line(&format!(
                "impl{params} PartialEq for {rec}{args} {{ fn eq(&self, other: &Self) -> bool {{ {cmp}.is_eq() }} }}"
            ));
        }
        self.line(&format!(
            "impl{params} PartialOrd for {rec}{args} {{ fn partial_cmp(&self, other: &Self) -> Option<::std::cmp::Ordering> {{ Some({cmp}) }} }}"
        ));
        self.line(&format!(
            "impl{params} ::ouro_rt::Key for {rec}{args} {{ fn key_cmp(&self, other: &Self) -> ::std::cmp::Ordering {{ {cmp} }} }}"
        ));
    }

    /// `==` on a record or enum that implements `Eq` calls its `eq`.
    pub(crate) fn partial_eq_impl(&mut self, rec: &str, params: &str, args: &str) {
        self.line(&format!(
            "impl{params} PartialEq for {rec}{args} {{ fn eq(&self, other: &Self) -> bool {{ <Self>::{}(self.clone(), other.clone()) }} }}",
            mangle("f", "eq")
        ));
    }

    /// An implementation: its hooks as functions taking the contract value
    /// first, and a function `i_X` that builds the contract value.
    pub(crate) fn impl_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let imp = typed.imp(id).expect("an implementation");
        let cid = imp
            .contract
            .expect("a checked implementation has a contract");
        let me = &typed.types[id.0 as usize].name;
        let cname = &typed.types[cid.0 as usize].name;
        let cm = typed.res.type_module(cid);
        let cty = rust_type(
            &Type::Named(cid, cname.as_str().into(), imp.args.clone()),
            typed,
        );
        let cinfo = typed.contract(cid).expect("a contract");
        for (hook, f) in &imp.funcs {
            self.line("");
            self.func = *f;
            let decl = typed.res.func_parts(self.tree, *f);
            self.decl_named(
                decl,
                mangle("j", &format!("{me}.{hook}")),
                Some(format!("&{cty}")),
            );
        }
        self.line("");
        self.line(&format!("pub(crate) fn {}() -> {cty} {{", mangle("i", me)));
        self.indent += 1;
        self.line(&format!("{} {{", item_path(typed, cm, &mangle("c", cname))));
        let decl = typed.res.type_parts(self.tree, id);
        for k in &cinfo.consts {
            let Some(&(_, m)) = imp.consts.iter().find(|(n, _)| *n == k.name) else {
                continue;
            };
            let Some(v::Member::Const(c)) = decl.members().items().nth(m) else {
                continue;
            };
            self.tail = false;
            let v = self.expr(c.value());
            self.line(&format!("    {}: {v},", mangle("v", &k.name)));
        }
        for k in phantom_params(cid, typed) {
            self.line(&format!("    __ph{k}: ::std::marker::PhantomData,"));
        }
        for h in &cinfo.hooks {
            let target = if imp.funcs.iter().any(|(n, _)| *n == h.name) {
                let j = mangle("j", &format!("{me}.{}", h.name));
                let hsig = typed.sigs[h.func.0 as usize]
                    .as_ref()
                    .expect("a checked hook has a signature");
                let map = typed.types[cid.0 as usize].instance(&imp.args);
                // An infallible implementation of a fallible hook is
                // adapted to return `Ok`.
                let wrap_ok = !hsig.raises.is_empty()
                    && typed.sigs
                        [imp.funcs.iter().find(|(n, _)| *n == h.name).unwrap().1 .0 as usize]
                        .as_ref()
                        .is_some_and(|s| s.raises.is_empty());
                let impl_fallible = !hsig.raises.is_empty() && !wrap_ok;
                if hsig.params.iter().any(|p| needs_conv(&p.ty, &map))
                    || needs_conv(&hsig.ret, &map)
                    || wrap_ok
                {
                    // The contract's field holds the generic representation;
                    // the implementation takes and returns flattened values.
                    let params: Vec<String> = hsig
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            format!("__a{i}: {}", rust_type(&generic_subst(&p.ty, &map), typed))
                        })
                        .collect();
                    let args: Vec<String> = hsig
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| conv(format!("__a{i}"), &p.ty, &map, false, 0))
                        .collect();
                    let call = format!("{j}(__t, {})", args.join(", "));
                    let ret = rust_type(&generic_subst(&hsig.ret, &map), typed);
                    let ok = ::std::string::String::from("::std::result::Result::Ok");
                    let (ret, body) = if wrap_ok {
                        (
                            format!("::std::result::Result<{ret}, crate::__Raised>"),
                            format!("{ok}({})", conv(call, &hsig.ret, &map, true, 0)),
                        )
                    } else if impl_fallible {
                        (
                            format!("::std::result::Result<{ret}, crate::__Raised>"),
                            format!(
                                "match {call} {{ {ok}(__v) => {ok}({}), ::std::result::Result::Err(__e) => ::std::result::Result::Err(__e) }}",
                                conv("__v".into(), &hsig.ret, &map, true, 0)
                            ),
                        )
                    } else {
                        (ret, conv(call, &hsig.ret, &map, true, 0))
                    };
                    format!("|__t: &{cty}, {}| -> {ret} {{ {body} }}", params.join(", "))
                } else {
                    j
                }
            } else {
                format!(
                    "{}{}",
                    item_path(typed, cm, &mangle("k", &format!("{cname}.{}", h.name))),
                    turbofish(&imp.args, typed)
                )
            };
            self.line(&format!("    {}: {target},", mangle("w", &h.name)));
        }
        self.line("}");
        self.indent -= 1;
        self.line("}");
    }

    /// `T implements C:` outside `T`'s declaration: each hook as a generic
    /// function, and the trait impl for `T` forwarding to them.
    pub(crate) fn ext_impl_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let imp = typed.imp(id).expect("an implementation");
        let (Some(target), Some(cid)) = (imp.target.clone(), imp.contract) else {
            return;
        };
        let params = &typed.types[id.0 as usize].params;
        let bounded = generic_params(params, true, typed);
        let cinfo = typed.contract(cid).expect("a contract");
        let fname = |hook: &str| mangle("j", &format!("ext{}_{hook}", id.0));
        for (hook, f) in &imp.funcs {
            self.line("");
            self.func = *f;
            let decl = typed.res.func_parts(self.tree, *f);
            self.decl_named(decl, fname(hook), None);
        }
        self.line("");
        let cmap = typed.types[cid.0 as usize].instance(&imp.args);
        self.line(&format!(
            "impl{bounded} {}{} for {} {{",
            self.contract_trait(cid),
            generics(&imp.args, typed),
            rust_type(&target, typed)
        ));
        for h in &cinfo.hooks {
            let sig = self.trait_sig(cid, h, &cmap);
            let sigp = typed.sigs[h.func.0 as usize].as_ref().expect("a signature");
            let selfish = sigp.params.first().is_some_and(|p| p.name == "self");
            let mut call: Vec<String> = sigp
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let v = mangle("v", &p.name);
                    if i == 0 && selfish {
                        return v;
                    }
                    let (normal, layout) = self.hook_layouts(cid, &p.ty, &cmap, &target);
                    relayout(v, &layout, &normal)
                })
                .collect();
            let body = if let Some(&(_, f)) = imp.funcs.iter().find(|(n, _)| *n == h.name) {
                if self.needs_loc(f) {
                    call.push("__loc".into());
                }
                let (normal, layout) = self.hook_layouts(cid, &sigp.ret, &cmap, &target);
                relayout_result(
                    format!("{}({})", fname(&h.name), call.join(", ")),
                    !sigp.raises.is_empty(),
                    &normal,
                    &layout,
                )
            } else {
                format!(
                    "{}{}({})",
                    item_path(
                        typed,
                        typed.res.type_module(cid),
                        &mangle(
                            "k",
                            &format!("{}.{}", typed.types[cid.0 as usize].name, h.name)
                        )
                    ),
                    "",
                    call.join(", ")
                )
            };
            self.line(&format!("    {sig} {{ {body} }}"));
        }
        self.line("}");
    }

    /// `X` (an implementation) or `Self` (in a default hook) used as a
    /// value: the contract value.
    pub(crate) fn contract_value(&self, id: DefId) -> String {
        if self.typed.contract(id).is_some() {
            return "this.clone()".into();
        }
        let name = &self.typed.types[id.0 as usize].name;
        let m = self.typed.res.type_module(id);
        format!("{}()", item_path(self.typed, m, &mangle("i", name)))
    }
}
