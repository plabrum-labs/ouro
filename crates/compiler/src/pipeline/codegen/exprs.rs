use super::*;

impl Gen<'_> {
    // ----- expressions -----------------------------------------------------

    /// A Rust expression for `e`, including any coercion the checker
    /// recorded at `e`.
    pub(crate) fn expr(&mut self, e: v::Expr) -> String {
        let mut raw = self.raw(e);
        if self.typed.unwraps.contains(&e.span()) {
            // The checker proved this value is not `None` here.
            raw = format!("{raw}.unwrap()");
        }
        match self.typed.coercions.get(&e.span()) {
            None => raw,
            Some(to) => {
                let from = self.ty(e).clone();
                coerce(raw, &from, to)
            }
        }
    }

    pub(super) fn raw(&mut self, e: v::Expr) -> String {
        match e {
            v::Expr::Int(i) => format!("({}i64)", int_value(i)),
            v::Expr::Float(f) => {
                format!("f64::from_bits({:#x}u64)", float_value(f).to_bits())
            }
            v::Expr::Str(s) => format!("::ouro_rt::Str::from({})", str_lit(s.text())),
            v::Expr::Bool(b) => bool_value(b).to_string(),
            v::Expr::NoneLit(_) => "()".into(),
            v::Expr::Fstr(f) => self.fstring(&f.parts().collect::<Vec<_>>()),
            v::Expr::Name(name) => match self.typed.res.uses.get(&e.span()) {
                Some(&Res::Value(f)) => self.value_ref(f),
                Some(&Res::Type(id)) => self.contract_value(id),
                Some(&Res::Func(f)) => self.func_value(f, self.func_path(f), e),
                _ => format!("{}.clone()", mangle("v", name.text())),
            },
            v::Expr::Attr(_)
                if matches!(
                    self.typed.res.uses.get(&e.span()),
                    Some(Res::Value(_) | Res::Type(_) | Res::Func(_))
                ) =>
            {
                match self.typed.res.uses.get(&e.span()) {
                    Some(&Res::Value(f)) => self.value_ref(f),
                    Some(&Res::Type(id)) => self.contract_value(id),
                    Some(&Res::Func(f)) => self.func_value(f, self.func_path(f), e),
                    _ => unreachable!(),
                }
            }
            v::Expr::Attr(attr) => {
                let (base, name) = (attr.base(), attr.name());
                if let Access::Variant(id, i) = self.typed.accesses[&e.span()] {
                    let targs = self.instance(e.span());
                    return self.build_variant(id, i, &[], &targs);
                }
                if let Access::Method(f) = self.typed.accesses[&e.span()] {
                    return self.func_value(f, self.method_path(f), e);
                }
                if let Access::FieldRef(id, i) = self.typed.accesses[&e.span()] {
                    return self.field_ref(e, id, i);
                }
                let b = self.expr(base);
                match self.typed.accesses[&e.span()] {
                    Access::ContractConst(cid, i) => {
                        let k = &self.typed.contract(cid).expect("a contract").consts[i];
                        format!("({b}).{}.clone()", mangle("v", &k.name))
                    }
                    Access::Field(..) => {
                        let read = format!("({b}).0.{}.clone()", mangle("v", name.text()));
                        let bt = self.ty(base);
                        let map = type_map(self.typed, bt);
                        match bt {
                            Type::Named(id, ..) => {
                                let declared = self
                                    .typed
                                    .record(*id)
                                    .and_then(|r| r.fields.iter().find(|f| f.name == name.text()));
                                match declared {
                                    Some(f) => conv(read, &f.ty, &map, false, 0),
                                    None => read,
                                }
                            }
                            _ => read,
                        }
                    }
                    Access::Value => b,
                    Access::Date(part) => match part {
                        DatePart::Year => format!("({b}).year()"),
                        DatePart::Month => format!("({b}).month()"),
                        DatePart::Day => format!("({b}).day()"),
                        DatePart::Weekday => format!("({b}).weekday()"),
                    },
                    Access::Property(f) => {
                        let callee = self.method_path(f);
                        self.loc_arg(f, e.span());
                        match self.extra_arg.take() {
                            Some(loc) => format!("{callee}({b}, {loc})"),
                            None => format!("{callee}({b})"),
                        }
                    }
                    Access::Variant(..) => unreachable!("handled above"),
                    Access::Method(_) | Access::FieldRef(..) => unreachable!("handled above"),
                }
            }
            v::Expr::Lambda(l) => self.lambda(e, l),
            v::Expr::Quote(q) => self.quote_expr(q),
            v::Expr::Hole(_) => unreachable!("a hole is only inside a quote"),
            v::Expr::Paren(p) => self.expr(p.inner()),
            v::Expr::Call(c) => self.call(e, c.func(), &c.args().collect::<Vec<_>>()),
            v::Expr::Unary(u) => {
                let (op, op_span, operand) = (unary_op(u), u.op().span(), u.operand());
                // `-5` is a literal, not a negation that could trap.
                if let (UnaryOp::Neg, v::Expr::Int(i)) = (op, strip_parens(operand)) {
                    if let Some(n) = int_value(i).checked_neg() {
                        if !self.typed.coercions.contains_key(&operand.span()) {
                            return format!("({n}i64)");
                        }
                    }
                }
                let v = self.expr(operand);
                if let Some(call) = self.typed.operators.get(&op_span) {
                    return self.operator_call(call, self.ty(operand).clone(), &[v], op_span);
                }
                match op {
                    UnaryOp::Not => format!("(!{v})"),
                    _ => unreachable!("`{op:?}` reached codegen without a contract"),
                }
            }
            v::Expr::Binary(b) => self.binary(bin_op(b), b.op().span(), b.lhs(), b.rhs()),
            v::Expr::Cond(cd) => {
                let c = self.expr(cd.cond());
                let a = self.expr(cd.then());
                let b = self.expr(cd.otherwise());
                format!("(if {c} {{ {a} }} else {{ {b} }})")
            }
            v::Expr::List(l) => {
                let items: Vec<v::Expr> = l.items().collect();
                let Type::List(elem) = self.ty(e).clone() else {
                    unreachable!("a list literal's type is a list")
                };
                let rt = rust_type(&elem, self.typed);
                if items.iter().any(|i| matches!(i, v::Expr::Spread(_))) {
                    let pushes: Vec<String> = items
                        .iter()
                        .map(|&i| match i {
                            v::Expr::Spread(x) => format!("__v.extend({});", self.expr(x.inner())),
                            _ => format!("__v.push({});", self.expr(i)),
                        })
                        .collect();
                    return format!(
                        "{{ let mut __v = ::std::vec::Vec::<{rt}>::new(); {} ::ouro_rt::List::<{rt}>::from_vec(__v) }}",
                        pushes.join(" ")
                    );
                }
                let vals: Vec<String> = items.iter().map(|&i| self.expr(i)).collect();
                format!(
                    "::ouro_rt::List::<{rt}>::from_vec(::std::vec![{}])",
                    vals.join(", ")
                )
            }
            v::Expr::Spread(_) => unreachable!("a spread is only in a list literal"),
            v::Expr::Tuple(t) => {
                let vals: Vec<String> = t.items().map(|i| self.expr(i)).collect();
                format!("({},)", vals.join(", "))
            }
            v::Expr::Comp(c) => self.comprehension(e, c.elem(), &c.clauses().collect::<Vec<_>>()),
            v::Expr::DictComp(c) => {
                self.comprehension(e, c.elem(), &c.clauses().collect::<Vec<_>>())
            }
            v::Expr::Dict(d) => self.dict_literal(e, &d.items().collect::<Vec<_>>()),
            v::Expr::Index(ix) => {
                let (base, index) = (ix.base(), ix.index());
                if let Some(call) = self.typed.operators.get(&e.span()) {
                    let (b, i) = (self.expr(base), self.expr(index));
                    return self.operator_call(call, self.ty(base).clone(), &[b, i], e.span());
                }
                unreachable!("indexing a non-record reached codegen")
            }
            v::Expr::Slice(sl) => {
                let (base, lo, hi) = (sl.base(), sl.lo(), sl.hi());
                let b = self.expr(base);
                let bound = |this: &mut Self, x: Option<v::Expr>| match x {
                    Some(x) => format!("::std::option::Option::Some({})", this.expr(x)),
                    None => "::std::option::Option::None".to_string(),
                };
                let (lo, hi) = (bound(self, lo), bound(self, hi));
                if let Some(call) = self.typed.operators.get(&e.span()) {
                    return self.operator_call(call, self.ty(base).clone(), &[b, lo, hi], e.span());
                }
                unreachable!("slicing a non-record reached codegen")
            }
            v::Expr::ErrorExpr(_) => {
                unreachable!("unsupported expression reached codegen")
            }
        }
    }

    /// `let v_a = v_a.clone(); ...` for each local used in `exprs` that is
    /// bound outside them and not at one of `exclude`: what a closure over
    /// `exprs` must own.
    pub(crate) fn captures(&self, exprs: &[v::Expr], exclude: &[Span]) -> String {
        let mut ids: Vec<LocalId> = Vec::new();
        for &e in exprs {
            local_uses(e, self.typed, &mut ids);
        }
        let inside = |span: Span| {
            exclude.contains(&span)
                || exprs
                    .iter()
                    .any(|e| e.span().start <= span.start && span.end <= e.span().end)
        };
        let mut names: Vec<String> = Vec::new();
        for id in ids {
            let local = self.typed.res.local(id);
            let name = mangle("v", &local.name);
            if !inside(local.span) && !names.contains(&name) {
                names.push(name);
            }
        }
        names
            .iter()
            .map(|n| format!("let {n} = {n}.clone(); "))
            .collect()
    }

    /// The record parameters of the instance `t`, bound to its arguments.
    pub(crate) fn owner_instance(&self, t: &Type) -> Vec<(TypeParamId, Type)> {
        self.typed.decl_of(t).map_or_else(Vec::new, |(id, args)| {
            self.typed.types[id.0 as usize].instance(&args)
        })
    }

    /// `r_Record::f_name`: the Rust path of a method or property.
    pub(crate) fn method_path(&self, f: FuncId) -> String {
        let owner = self.typed.res.func_locs[f.0 as usize]
            .owner
            .expect("a method has an owner");
        let record = &self.typed.types[owner.0 as usize].name;
        let name = self.typed.res.func_parts(self.tree, f).name().text();
        let m = self.typed.res.type_module(owner);
        let prefix = if self.typed.enum_info(owner).is_some() {
            "e"
        } else {
            "r"
        };
        format!(
            "{}::{}",
            item_path(self.typed, m, &mangle(prefix, record)),
            mangle("f", name)
        )
    }

    /// A read of top-level value `f`.
    pub(super) fn value_ref(&self, f: FuncId) -> String {
        let name = self.typed.res.func_parts(self.tree, f).name().text();
        format!(
            "{}()",
            item_path(
                self.typed,
                self.typed.res.func_module(f),
                &mangle("g", name)
            )
        )
    }

    /// The type arguments a generic call or construction was checked with.
    pub(crate) fn instance(&self, span: Span) -> Vec<Type> {
        self.typed.instances.get(&span).cloned().unwrap_or_default()
    }

    /// A call that left out `names` passes `Names.AsWritten` after its other
    /// arguments.
    fn default_names_arg(&mut self, span: Span) {
        if !self.typed.default_names.contains(&span) {
            return;
        }
        let names = self
            .typed
            .res
            .library_item("json", "Names")
            .expect("`names` was checked against `Names`");
        self.extra_arg = Some(self.build_variant(names, 0, &[], &[]));
    }

    /// Construction, wrapping a value, method calls and `replace`.
    pub(crate) fn special_call(
        &mut self,
        kind: CallKind,
        span: Span,
        func: v::Expr,
        args: &[v::Arg],
    ) -> String {
        match kind {
            CallKind::Wrap(id) => {
                let built = self.expr(args[0].value());
                self.checked_value(id, span, built)
            }
            CallKind::ToStr => {
                let v = self.shown(args[0].value());
                format!("::ouro_rt::to_str(&{v})")
            }
            CallKind::Convert(call) => {
                let x = args[0].value();
                let v = self.expr(x);
                self.operator_call(&call, self.ty(x).clone(), &[v], span)
            }
            CallKind::FnValue => {
                let pass_with = std::mem::take(&mut self.pass_with);
                let t = self.fresh();
                let f = self.expr(func);
                let (prelude, mut vals) = self.value_call_args(span, func, args);
                if pass_with {
                    vals.push("__with".to_string());
                    return format!("{{ let {t} = {f}; {prelude}({t}.0)({}) }}", vals.join(", "));
                }
                let call = self.failing(span, format!("({t}.0)({})", vals.join(", ")));
                format!("{{ let {t} = {f}; {prelude}{call} }}")
            }
            CallKind::DateOf => self.ordered_call(
                "::ouro_rt::Date::of",
                None,
                &["year", "month", "day"],
                args,
                None,
            ),
            CallKind::DateTimeOf => self.ordered_call(
                "::ouro_rt::DateTime::of",
                None,
                &[
                    "year",
                    "month",
                    "day",
                    "hour",
                    "minute",
                    "second",
                    "offset_minutes",
                ],
                args,
                None,
            ),
            CallKind::Variant(id, i) => {
                let typed = self.typed;
                let v = &typed.enum_info(id).expect("an enum").variants[i];
                // Fields in argument order: Rust evaluates a struct
                // literal's fields in the order written.
                let mut parts = Vec::new();
                let mut positional = 0;
                let map = typed.types[id.0 as usize].instance(&self.instance(span));
                for a in args {
                    let field = match a.name() {
                        Some(n) => n.text().to_string(),
                        None => {
                            let f = v.fields[positional].name.clone();
                            positional += 1;
                            f
                        }
                    };
                    let value = self.expr(a.value());
                    let declared = &v.fields.iter().find(|f| f.name == field).unwrap().ty;
                    let value = conv(value, declared, &map, true, 0);
                    parts.push(format!("{}: {value}", mangle("v", &field)));
                }
                self.build_variant(id, i, &parts, &self.instance(span))
            }
            CallKind::Method { func: f, receiver } => {
                let arg_nodes = self.with_defaults(span, args);
                let args = &arg_nodes.iter().map(v::Arg::of).collect::<Vec<_>>();
                let sig = self.typed.sigs[f.0 as usize].clone().unwrap();
                let callee = format!(
                    "{}{}",
                    self.method_path(f),
                    turbofish(&self.instance(span), self.typed)
                );
                let mut map: Vec<(TypeParamId, Type)> = sig
                    .tparams
                    .iter()
                    .zip(self.instance(span))
                    .map(|(p, t)| (p.id, t))
                    .collect();
                let v::Expr::Attr(attr) = func else {
                    unreachable!("a method call's callee is a field access")
                };
                let base = attr.base();
                if receiver {
                    map.extend(self.owner_instance(self.ty(base)));
                }
                let skip = usize::from(receiver);
                let names: Vec<&str> = sig.params[skip..].iter().map(|p| p.name.as_str()).collect();
                let decl: Vec<Type> = sig.params[skip..].iter().map(|p| p.ty.clone()).collect();
                let recv = receiver.then(|| self.expr(base));
                self.default_names_arg(span);
                self.loc_arg(f, span);
                let generic = (!map.is_empty()).then_some((&decl[..], &map[..]));
                let v = self.ordered_call(&callee, recv, &names, args, generic);
                let v = self.at_caller(f, span, v);
                let v = self.failing(span, v);
                conv(v, &sig.ret, &map, false, 0)
            }
            CallKind::BoundHook {
                hook,
                contract,
                args: cargs,
                tparam,
                receiver,
            } => {
                let sig = self.typed.sigs[hook.0 as usize].clone().unwrap();
                let name = self.typed.res.func_parts(self.tree, hook).name().text();
                let callee = format!(
                    "<{} as {}{}>::{}",
                    mangle("t", &tparam),
                    self.contract_trait(contract),
                    generics(&cargs, self.typed),
                    mangle("f", name)
                );
                let v::Expr::Attr(attr) = func else {
                    unreachable!("a bound hook call's callee is a field access")
                };
                let base = attr.base();
                let skip = usize::from(receiver);
                let names: Vec<&str> = sig.params[skip..].iter().map(|p| p.name.as_str()).collect();
                let recv = receiver.then(|| self.expr(base));
                self.default_names_arg(span);
                self.hook_loc_arg(contract, name, span);
                let v = self.ordered_call(&callee, recv, &names, args, None);
                let v = self.at_caller(hook, span, v);
                self.failing(span, v)
            }
            CallKind::TypeHook {
                hook,
                contract,
                args: cargs,
            } => {
                let sig = self.typed.sigs[hook.0 as usize].clone().unwrap();
                let name = self.typed.res.func_parts(self.tree, hook).name().text();
                let v::Expr::Attr(attr) = func else {
                    unreachable!("a hook call's callee is a field access")
                };
                let base = attr.base();
                let callee = format!(
                    "<{} as {}{}>::{}",
                    rust_type(&self.ty(base).clone(), self.typed),
                    self.contract_trait(contract),
                    generics(&cargs, self.typed),
                    mangle("f", name)
                );
                let names: Vec<&str> = sig.params[1..].iter().map(|p| p.name.as_str()).collect();
                let recv = Some(self.expr(base));
                self.default_names_arg(span);
                self.hook_loc_arg(contract, name, span);
                let v = self.ordered_call(&callee, recv, &names, args, None);
                let v = self.at_caller(hook, span, v);
                self.failing(span, v)
            }
            CallKind::ImplHook(f) => {
                let sig = self.typed.sigs[f.0 as usize].clone().unwrap();
                let owner = self.typed.res.func_locs[f.0 as usize]
                    .owner
                    .expect("a hook has an owner");
                let me = &self.typed.types[owner.0 as usize].name;
                let hook = self.typed.res.func_parts(self.tree, f).name().text();
                let m = self.typed.res.type_module(owner);
                let callee = item_path(self.typed, m, &mangle("j", &format!("{me}.{hook}")));
                let v::Expr::Attr(attr) = func else {
                    unreachable!("a hook call's callee is a field access")
                };
                let base = attr.base();
                let recv = format!("&{}", self.expr(base));
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let v = self.ordered_call(&callee, Some(recv), &names, args, None);
                self.failing(span, v)
            }
            CallKind::Hook => {
                let v::Expr::Attr(attr) = func else {
                    unreachable!("a hook call's callee is a field access")
                };
                let (base, name) = (attr.base(), attr.name().text());
                let Type::Named(cid, ..) = self.ty(base).clone() else {
                    unreachable!("a hook is called on a contract value")
                };
                let hook = self
                    .typed
                    .contract(cid)
                    .and_then(|c| c.hooks.iter().find(|h| h.name == name))
                    .expect("a checked hook exists");
                let sig = self.typed.sigs[hook.func.0 as usize].clone().unwrap();
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let t = self.fresh();
                let map = type_map(self.typed, self.ty(base));
                let decl: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
                let recv = self.expr(base);
                let call = self.ordered_call(
                    &format!("({t}.{})", mangle("w", name)),
                    Some(format!("&{t}")),
                    &names,
                    args,
                    Some((&decl, &map)),
                );
                let call = self.failing(span, call);
                let call = conv(call, &sig.ret, &map, false, 0);
                format!("{{ let {t} = {recv}; {call} }}")
            }
            CallKind::Construct(id) => {
                // Fields in argument order (Rust evaluates a struct
                // literal's fields in the order written), then defaults.
                let typed = self.typed;
                let info = typed.record(id).expect("a record");
                let mut parts = Vec::new();
                let mut given = vec![false; info.fields.len()];
                let map = typed.types[id.0 as usize].instance(&self.instance(span));
                for a in args {
                    let name = a.name().expect("named field").text();
                    let i = info.fields.iter().position(|f| f.name == *name).unwrap();
                    given[i] = true;
                    let v = self.expr(a.value());
                    let v = conv(v, &info.fields[i].ty, &map, true, 0);
                    parts.push(format!("{}: {v}", mangle("v", name)));
                }
                let generic = !typed.types[id.0 as usize].params.is_empty();
                for (f, given) in info.fields.iter().zip(given) {
                    if !given {
                        let default = f.default.as_ref().expect("a missing field has a default");
                        let v = if generic {
                            let name = &typed.types[id.0 as usize].name;
                            let m = typed.res.type_module(id);
                            format!(
                                "{}{}::{}()",
                                item_path(typed, m, &mangle("r", name)),
                                turbofish(&self.instance(span), typed),
                                Self::default_fn(&f.name)
                            )
                        } else {
                            self.expr(v::Expr::of(default))
                        };
                        parts.push(format!("{}: {v}", mangle("v", &f.name)));
                    }
                }
                let built = self.build(id, &parts, &self.instance(span));
                self.checked_value(id, span, built)
            }
            CallKind::Replace(id) => {
                let typed = self.typed;
                let info = typed.record(id).expect("a record");
                let t = self.fresh();
                let map = type_map(typed, self.ty(args[0].value()));
                let base = self.expr(args[0].value());
                let mut parts = Vec::new();
                let mut given = vec![false; info.fields.len()];
                for a in &args[1..] {
                    let name = a.name().expect("named field").text();
                    let i = info.fields.iter().position(|f| f.name == *name).unwrap();
                    given[i] = true;
                    let v = self.expr(a.value());
                    let v = conv(v, &info.fields[i].ty, &map, true, 0);
                    parts.push(format!("{}: {v}", mangle("v", name)));
                }
                for (f, given) in info.fields.iter().zip(given) {
                    if !given {
                        let n = mangle("v", &f.name);
                        parts.push(format!("{n}: {t}.0.{n}.clone()"));
                    }
                }
                let built = self.build(id, &parts, &[]);
                let built = format!("{{ let {t} = {base}; {built} }}");
                self.checked_value(id, span, built)
            }
        }
    }

    pub(crate) fn builtin(&mut self, call: v::Expr, b: Builtin, args: &[v::Arg]) -> String {
        match b {
            Builtin::Date => unreachable!("`Date(...)` reached codegen"),
            Builtin::DateTime => unreachable!("`DateTime(...)` reached codegen"),
            Builtin::FullMatch => {
                let callee = format!(
                    "(|s: ::ouro_rt::Str, p: ::ouro_rt::Str| ::ouro_rt::full_match(&s, &p, {}))",
                    self.loc(call.span())
                );
                self.ordered_call(&callee, None, &["s", "pattern"], args, None)
            }
            Builtin::HostDefinition => self.ordered_call(
                "(|n| crate::__from_node(::ouro_syntax::macros::definition(crate::__to_node(&n))))",
                None,
                &["name"],
                args,
                None,
            ),
            Builtin::Collect => self.ordered_call(
                "(|t, i| ::ouro_syntax::macros::collect(crate::__Quote::node(&t), crate::__Quote::node(&i)))",
                None,
                &["target", "item"],
                args,
                None,
            ),
            Builtin::Now => self.ordered_call("::ouro_rt::DateTime::now", None, &[], args, None),
            Builtin::Replace => unreachable!("`replace` is a special call"),
        }
    }
}
