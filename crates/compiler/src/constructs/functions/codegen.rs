use crate::driver::span::Span;
use crate::pipeline::codegen::*;
use crate::pipeline::codegen::{arg_order, block_has_tail_call, fn_dyn, with_type, TMap};
use crate::pipeline::sema::resolve::{FuncId, Res};
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::sema::types::{Type, TypeParamId};
use crate::pipeline::tree::{v, Node, View};
use std::fmt::Write as _;

impl Gen<'_> {
    pub(crate) fn decl(&mut self, decl: v::DeclParts) {
        self.decl_named(decl, mangle("f", decl.name().text()), None);
    }

    /// A function named `name`. `this`: the type of the hook's first
    /// parameter, the contract value itself (see `contract_decl`).
    pub(crate) fn decl_named(&mut self, decl: v::DeclParts, name: String, this: Option<String>) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked function has a signature");
        if decl.stub().is_some() {
            return;
        }
        if decl.external().is_some() {
            self.extern_decl(decl, &sig, &name);
            return;
        }
        let body = decl.body().expect("a checked function has a body");
        if sig.lends {
            self.lending_decl(&sig, body, &name);
            return;
        }
        self.tail = block_has_tail_call(body, self.func, self.typed);
        let mutable = if self.tail { "mut " } else { "" };
        let params: Vec<String> = this
            .iter()
            .map(|t| format!("this: {t}"))
            .chain(
                sig.params
                    .iter()
                    .filter(|p| !matches!(p.ty, Type::TypeOf(_)))
                    .map(|p| {
                        let t = rust_type(&p.ty, self.typed);
                        format!("{mutable}{}: {t}", mangle("v", &p.name))
                    }),
            )
            .chain(
                self.needs_loc(self.func)
                    .then(|| "__loc: &::ouro_rt::Loc".to_string()),
            )
            .collect();
        let fallible = !sig.raises.is_empty();
        let ret = rust_type(&sig.ret, self.typed);
        let ret = if fallible {
            format!("::std::result::Result<{ret}, crate::__Raised>")
        } else {
            ret
        };
        let gen = generic_params(&sig.tparams, true, self.typed);
        // An error type with type parameters (`RuleFailed[E]`) is raised and
        // caught through the `__Error` trait, which the item must require.
        let wh = match self.typed.error_bounds.get(&self.func) {
            Some(ts) => {
                let mut ts: Vec<String> = ts
                    .iter()
                    .map(|t| format!("{}: crate::__Error", rust_type(t, self.typed)))
                    .collect();
                ts.sort();
                format!(" where {}", ts.join(", "))
            }
            None => String::new(),
        };
        self.targets.clear();
        self.caught.clear();
        self.line(&format!(
            "pub(crate) fn {name}{gen}({}) -> {ret}{wh} {{",
            params.join(", ")
        ));
        self.indent += 1;
        if self.tail {
            self.line("'__tail: loop {");
            self.indent += 1;
            self.block_stmts(body);
            if sig.ret == Type::None {
                self.line(if fallible {
                    "return ::std::result::Result::Ok(());"
                } else {
                    "return;"
                });
            }
            self.indent -= 1;
            self.line("}");
        } else {
            self.block_stmts(body);
            if fallible && sig.ret == Type::None {
                self.line("::std::result::Result::Ok(())");
            }
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Evaluate every argument into a temporary (in source order), assign
    /// them to the parameters, and start the loop again.
    pub(crate) fn tail_call(&mut self, span: Span, args: &[v::Arg]) {
        let arg_nodes = self.with_defaults(span, args);
        let args = &arg_nodes.iter().map(v::Arg::of).collect::<Vec<_>>();
        let sig = self.typed.sigs[self.func.0 as usize].clone().unwrap();
        let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
        let order = arg_order(&names, args);
        let is_type = |ai: usize| {
            order
                .iter()
                .position(|&x| x == ai)
                .is_some_and(|pi| matches!(sig.params[pi].ty, Type::TypeOf(_)))
        };
        self.line("{");
        self.indent += 1;
        let mut temps = Vec::new();
        for (ai, a) in args.iter().enumerate() {
            let t = self.fresh();
            if !is_type(ai) {
                let v = self.expr(a.value());
                self.line(&format!("let {t} = {v};"));
            }
            temps.push(t);
        }
        for (pi, (param, &arg)) in names.iter().zip(&order).enumerate() {
            if matches!(sig.params[pi].ty, Type::TypeOf(_)) {
                continue;
            }
            let p = mangle("v", param);
            self.line(&format!("{p} = {};", temps[arg]));
        }
        self.line("continue '__tail;");
        self.indent -= 1;
        self.line("}");
    }

    /// `args` and, as keyword arguments after them, the defaults of the
    /// parameters the call at `span` left out.
    pub(crate) fn with_defaults(&self, span: Span, args: &[v::Arg]) -> Vec<Node> {
        let mut all: Vec<Node> = args.iter().map(|a| a.node().clone()).collect();
        for (name, key) in self.typed.omitted.get(&span).into_iter().flatten() {
            let name = v::Name::new(*key, name);
            all.push(v::Arg::new(
                *key,
                Some(name),
                self.typed.param_defaults[key].clone(),
            ));
        }
        all
    }

    /// A function value for `def` or method `f`, whose Rust function is at
    /// `path`: a closure that calls it. `e` is the expression, whose type
    /// says which defaults the closure takes as `Option` parameters and,
    /// for a generic function, which instance it is.
    pub(crate) fn func_value(&mut self, f: FuncId, path: String, e: v::Expr) -> String {
        let sig = self.typed.sigs[f.0 as usize].clone().expect("a signature");
        let keys = match self.ty(e) {
            Type::Fn { keys, .. } => keys.clone(),
            _ => Default::default(),
        };
        let inst = self.instance(e.span());
        let map: Vec<(TypeParamId, Type)> = sig
            .tparams
            .iter()
            .zip(&inst)
            .map(|(p, t)| (p.id, t.clone()))
            .collect();
        let path = format!("{path}{}", turbofish(&inst, self.typed));
        let params: Vec<Type> = sig.params.iter().map(|p| p.ty.subst(&map)).collect();
        let ret = sig.ret.subst(&map);
        let names: Vec<String> = (0..params.len()).map(|i| format!("__a{i}")).collect();
        let typed_names: Vec<String> = names
            .iter()
            .zip(&params)
            .enumerate()
            .map(|(i, (n, t))| {
                let t = rust_type(t, self.typed);
                if keys.default_at(i) {
                    format!("{n}: ::std::option::Option<{t}>")
                } else {
                    format!("{n}: {t}")
                }
            })
            .collect();
        let mut args = Vec::new();
        for (i, n) in names.iter().enumerate() {
            let key = sig.params[i].span;
            args.push(match key.filter(|_| keys.default_at(i)) {
                Some(k) => {
                    let d = self.expr(v::Expr::of(&self.typed.param_defaults[&k]));
                    format!("{n}.unwrap_or_else(|| {d})")
                }
                None => conv(n.clone(), &sig.params[i].ty, &map, true, 0),
            });
        }
        if sig.lends {
            let with = with_type(&ret, self.typed);
            let dyn_ty = fn_dyn(&params, &ret, true, self.typed);
            let call = format!("{path}({}, __w)", args.join(", "));
            return format!(
                "::ouro_rt::Func::<{dyn_ty}>(::std::rc::Rc::new(|{}, __w: {with}| {call}))",
                typed_names.join(", ")
            );
        }
        let call = conv(
            format!("{path}({})", args.join(", ")),
            &sig.ret,
            &map,
            false,
            0,
        );
        let body = if sig.raises.is_empty() {
            format!("::std::result::Result::Ok({call})")
        } else {
            call
        };
        let dyn_ty = fn_dyn_keys(&params, &ret, false, &keys, self.typed);
        format!(
            "::ouro_rt::Func::<{dyn_ty}>(::std::rc::Rc::new(|{}| {body}))",
            typed_names.join(", ")
        )
    }

    /// `T.hook` as a function value: a closure calling the bound hook.
    pub(crate) fn bound_hook_value(&mut self, e: v::Expr) -> String {
        let Some(CallKind::BoundHook {
            hook,
            contract,
            args: cargs,
            tparam,
            ..
        }) = self.typed.calls.get(&e.span()).cloned()
        else {
            unreachable!("checked by the caller")
        };
        let Type::Fn {
            params,
            ret,
            raises,
            ..
        } = self.ty(e).clone()
        else {
            unreachable!("a bound hook value has a function type")
        };
        let name = self.typed.res.func_parts(self.tree, hook).name().text();
        let callee = format!(
            "<{} as {}{}>::{}",
            mangle("t", &tparam),
            self.contract_trait(contract),
            generics(&cargs, self.typed),
            mangle("f", name)
        );
        self.hook_loc_arg(contract, name, e.span());
        let loc = self.extra_arg.take();
        let names: Vec<String> = (0..params.len()).map(|i| format!("__a{i}")).collect();
        let typed_names: Vec<String> = names
            .iter()
            .zip(&params)
            .map(|(n, t)| format!("{n}: {}", rust_type(t, self.typed)))
            .collect();
        let call_args: Vec<String> = names.iter().cloned().chain(loc).collect();
        let call = format!("{callee}({})", call_args.join(", "));
        let body = if raises.is_empty() {
            format!("::std::result::Result::Ok({call})")
        } else {
            call
        };
        let dyn_ty = fn_dyn(&params, &ret, false, self.typed);
        format!(
            "::ouro_rt::Func::<{dyn_ty}>(::std::rc::Rc::new(|{}| {body}))",
            typed_names.join(", ")
        )
    }

    /// The `let` statements that evaluate the arguments of a call through
    /// the function value `func` in source order, and the argument list in
    /// parameter order: a parameter that takes its default is `Some(arg)`
    /// or `None`.
    pub(crate) fn value_call_args(
        &mut self,
        span: Span,
        func: v::Expr,
        args: &[v::Arg],
    ) -> (String, Vec<String>) {
        let slots = self
            .typed
            .value_args
            .get(&span)
            .cloned()
            .unwrap_or_else(|| (0..args.len()).map(Some).collect());
        let keys = match self.ty(func) {
            Type::Fn { keys, .. } => keys.clone(),
            _ => Default::default(),
        };
        let mut prelude = String::new();
        let temps: Vec<String> = args
            .iter()
            .map(|a| {
                let t = self.fresh();
                let v = self.expr(a.value());
                prelude += &format!("let {t} = {v}; ");
                t
            })
            .collect();
        let vals = slots
            .iter()
            .enumerate()
            .map(|(i, s)| match s {
                Some(a) if keys.default_at(i) => {
                    format!("::std::option::Option::Some({})", temps[*a])
                }
                Some(a) => temps[*a].clone(),
                None => "::std::option::Option::None".to_string(),
            })
            .collect();
        (prelude, vals)
    }

    /// The Rust path of top-level function `f`.
    pub(crate) fn func_path(&self, f: FuncId) -> String {
        let name = &self.typed.res.func_parts(self.tree, f).name().text();
        item_path(
            self.typed,
            self.typed.res.func_module(f),
            &mangle("f", name),
        )
    }

    pub(crate) fn call(&mut self, call: v::Expr, func: v::Expr, args: &[v::Arg]) -> String {
        if let Some(kind) = self.typed.calls.get(&call.span()).cloned() {
            return self.special_call(kind, call.span(), func, args);
        }
        let res = self.typed.res.uses.get(&func.span()).copied();
        let pass_with = std::mem::take(&mut self.pass_with);
        match res {
            Some(Res::Func(id)) if self.is_json_fn(id, "checked_at") => {
                self.json_checked_call(call, args)
            }
            Some(Res::Func(id)) if self.typed.res.is_core_fn(self.tree, id, "print") => {
                let shown = self.shown(args[0].value());
                format!("::ouro_rt::print(&[&{shown} as &dyn ::ouro_rt::Show])")
            }
            Some(Res::Func(id)) => {
                let arg_nodes = self.with_defaults(call.span(), args);
                let args = &arg_nodes.iter().map(v::Arg::of).collect::<Vec<_>>();
                let loc = self.needs_loc(id).then(|| {
                    if self.has_loc() {
                        "__loc".to_string()
                    } else {
                        self.loc(call.span())
                    }
                });
                self.extra_arg = match (loc, pass_with) {
                    (Some(l), true) => Some(format!("{l}, __with")),
                    (None, true) => Some("__with".to_string()),
                    (l, false) => l,
                };
                let sig = self.typed.sigs[id.0 as usize].clone().unwrap();
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let name = format!(
                    "{}{}",
                    self.func_path(id),
                    turbofish(&self.instance(call.span()), self.typed)
                );
                let map: Vec<(TypeParamId, Type)> = sig
                    .tparams
                    .iter()
                    .zip(self.instance(call.span()))
                    .map(|(p, t)| (p.id, t))
                    .collect();
                let decl: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
                let v = self.ordered_call(&name, None, &names, args, Some((&decl, &map)));
                if pass_with {
                    return v;
                }
                let v = self.failing(call.span(), v);
                conv(v, &sig.ret, &map, false, 0)
            }
            Some(Res::Builtin(b)) => self.builtin(b, args),
            _ => unreachable!("call of a non-function reached codegen"),
        }
    }

    /// `callee(receiver, args...)` with the arguments in parameter order.
    /// Keyword arguments out of order are evaluated into temporaries first,
    /// so evaluation stays in source order (receiver first), as in Python.
    ///
    /// `generic`: the declared parameter types and the instance, when the
    /// callee is generic: arguments are converted to its representation.
    pub(crate) fn ordered_call(
        &mut self,
        callee: &str,
        receiver: Option<String>,
        params: &[&str],
        args: &[v::Arg],
        generic: Option<(&[Type], &TMap)>,
    ) -> String {
        let extra = self.extra_arg.take();
        let order = arg_order(params, args);
        let in_order = order.iter().enumerate().all(|(i, &a)| i == a);
        let dropped = |ai: usize| match (generic, order.iter().position(|&x| x == ai)) {
            (Some((decl, _)), Some(pi)) => matches!(decl[pi], Type::TypeOf(_)),
            _ => false,
        };
        let arg_value = |this: &mut Self, ai: usize| {
            let v = this.expr(args[ai].value());
            match (generic, order.iter().position(|&x| x == ai)) {
                (Some((decl, map)), Some(pi)) => conv(v, &decl[pi], map, true, 0),
                _ => v,
            }
        };
        if in_order {
            let mut vals: Vec<String> = receiver.into_iter().collect();
            for ai in (0..args.len()).filter(|&ai| !dropped(ai)) {
                vals.push(arg_value(self, ai));
            }
            vals.extend(extra);
            return format!("{callee}({})", vals.join(", "));
        }
        let mut s = String::from("{ ");
        let mut temps = Vec::new();
        let recv = receiver.map(|r| {
            let t = self.fresh();
            let _ = write!(s, "let {t} = {r}; ");
            t
        });
        for ai in 0..args.len() {
            let t = self.fresh();
            if !dropped(ai) {
                let v = arg_value(self, ai);
                let _ = write!(s, "let {t} = {v}; ");
            }
            temps.push(t);
        }
        let vals: Vec<&str> = recv
            .iter()
            .map(String::as_str)
            .chain(
                order
                    .iter()
                    .filter(|&&i| !dropped(i))
                    .map(|&i| temps[i].as_str()),
            )
            .chain(extra.as_deref())
            .collect();
        let _ = write!(s, "{callee}({}) }}", vals.join(", "));
        s
    }
}
