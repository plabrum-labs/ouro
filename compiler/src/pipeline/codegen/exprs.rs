use super::*;

impl Gen<'_> {
    // ----- expressions -----------------------------------------------------

    /// A Rust expression for `e`, including any coercion the checker
    /// recorded at `e`.
    pub(crate) fn expr(&mut self, e: &Expr) -> String {
        let mut raw = self.raw(e);
        if self.typed.unwraps.contains(&e.span) {
            // The checker proved this value is not `None` here.
            raw = format!("{raw}.unwrap()");
        }
        match self.typed.coercions.get(&e.span) {
            None => raw,
            Some(to) => {
                let from = self.ty(e).clone();
                coerce(raw, &from, to)
            }
        }
    }

    pub(super) fn raw(&mut self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(v) => format!("({v}i64)"),
            ExprKind::Float(v) => {
                format!("f64::from_bits({:#x}u64)", v.to_bits())
            }
            ExprKind::Str(s) => format!("::ouro_rt::Str::from({})", str_lit(s)),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::None => "()".into(),
            ExprKind::FStr(parts) => self.fstring(parts),
            ExprKind::Name(_) | ExprKind::Field { .. }
                if self.typed.deps.guard_names.contains(&e.span) =>
            {
                match self.typed.res.uses.get(&e.span) {
                    Some(&Res::Func(f)) => self.guard_ref(f),
                    _ => unreachable!("a guard name is a function"),
                }
            }
            ExprKind::Name(_) | ExprKind::Field { .. }
                if matches!(
                    self.typed.res.uses.get(&e.span),
                    Some(&(Res::Value(f) | Res::Func(f))) if self.is_dependency_func(f)
                ) =>
            {
                match self.typed.res.uses.get(&e.span) {
                    Some(&(Res::Value(f) | Res::Func(f))) => self.dependency_ref(f),
                    _ => unreachable!(),
                }
            }
            ExprKind::Name(name) => match self.typed.res.uses.get(&e.span) {
                Some(&Res::Value(f)) => self.value_ref(f),
                Some(&Res::Type(id)) => self.contract_value(id),
                Some(&Res::Func(f)) => self.func_value(f, self.func_path(f), e),
                _ => format!("{}.clone()", mangle("v", name)),
            },
            ExprKind::Field { .. }
                if matches!(
                    self.typed.res.uses.get(&e.span),
                    Some(Res::Value(_) | Res::Type(_) | Res::Func(_))
                ) =>
            {
                match self.typed.res.uses.get(&e.span) {
                    Some(&Res::Value(f)) => self.value_ref(f),
                    Some(&Res::Type(id)) => self.contract_value(id),
                    Some(&Res::Func(f)) => self.func_value(f, self.func_path(f), e),
                    _ => unreachable!(),
                }
            }
            ExprKind::Field { base, name } if self.typed.relation_reads.contains_key(&e.span) => {
                let b = self.expr(base);
                let slot = format!("__{}", name.name);
                if matches!(self.ty(e), Type::Optional(_)) {
                    format!("({b}).0.{slot}.get_opt().cloned()")
                } else {
                    format!("({b}).0.{slot}.get().clone()")
                }
            }
            ExprKind::Field { base, name } => {
                if let Access::Variant(id, i) = self.typed.accesses[&e.span] {
                    let targs = self.instance(e.span);
                    return self.build_variant(id, i, &[], &targs);
                }
                if let Access::Descriptor(imp) = self.typed.accesses[&e.span] {
                    let me = &self.typed.types[imp.0 as usize].name;
                    let m = self.typed.res.type_module(imp);
                    return format!("{}()", item_path(self.typed, m, &mangle("p", me)));
                }
                if let Access::Method(f) = self.typed.accesses[&e.span] {
                    return self.func_value(f, self.method_path(f), e);
                }
                if let Access::FieldRef(id, i) = self.typed.accesses[&e.span] {
                    return self.field_ref(e, id, i);
                }
                let b = self.expr(base);
                match self.typed.accesses[&e.span] {
                    Access::ContractConst(cid, i) => {
                        let k = &self.typed.contract(cid).expect("a contract").consts[i];
                        format!("({b}).{}.clone()", mangle("v", &k.name))
                    }
                    Access::Descriptor(_) => unreachable!("handled above"),
                    Access::Field(..) => {
                        let read = format!("({b}).0.{}.clone()", mangle("v", &name.name));
                        let bt = self.ty(base);
                        let map = type_map(self.typed, bt);
                        match bt {
                            Type::Named(id, ..) => {
                                let declared = self
                                    .typed
                                    .record(*id)
                                    .and_then(|r| r.fields.iter().find(|f| f.name == name.name));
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
                        self.loc_arg(f, e.span);
                        match self.extra_arg.take() {
                            Some(loc) => format!("{callee}({b}, {loc})"),
                            None => format!("{callee}({b})"),
                        }
                    }
                    Access::Variant(..) => unreachable!("handled above"),
                    Access::Method(_) | Access::FieldRef(..) => unreachable!("handled above"),
                }
            }
            ExprKind::Lambda(l) => self.lambda(e, l),
            ExprKind::Quote(q) => self.quote_expr(q),
            ExprKind::Hole(_) => unreachable!("a hole is only inside a quote"),
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Call { func, args } => self.call(e, func, args),
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => {
                // `-5` is a literal, not a negation that could trap.
                if let (UnaryOp::Neg, ExprKind::Int(v)) = (op, &strip_parens(operand).kind) {
                    if let Some(n) = v.checked_neg() {
                        if !self.typed.coercions.contains_key(&operand.span) {
                            return format!("({n}i64)");
                        }
                    }
                }
                let v = self.expr(operand);
                if let Some(call) = self.typed.operators.get(op_span) {
                    return self.operator_call(call, self.ty(operand).clone(), &[v]);
                }
                match (op, self.ty(operand)) {
                    (UnaryOp::Not, _) => format!("(!{v})"),
                    (UnaryOp::Invert, _) => unreachable!("`~` reached codegen without a contract"),
                    (UnaryOp::Neg, Type::Int) => {
                        format!("::ouro_rt::neg({v}, {})", self.loc(*op_span))
                    }
                    (UnaryOp::Neg, _) => format!("(-{v})"),
                }
            }
            ExprKind::Binary {
                op,
                op_span,
                lhs,
                rhs,
            } => self.binary(*op, *op_span, lhs, rhs),
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                let c = self.expr(cond);
                let a = self.expr(then);
                let b = self.expr(otherwise);
                format!("(if {c} {{ {a} }} else {{ {b} }})")
            }
            ExprKind::List(items) => {
                let Type::List(elem) = self.ty(e).clone() else {
                    unreachable!("a list literal's type is a list")
                };
                let rt = rust_type(&elem, self.typed);
                if items.iter().any(|i| matches!(i.kind, ExprKind::Spread(_))) {
                    let pushes: Vec<String> = items
                        .iter()
                        .map(|i| match &i.kind {
                            ExprKind::Spread(x) => format!("__v.extend({});", self.expr(x)),
                            _ => format!("__v.push({});", self.expr(i)),
                        })
                        .collect();
                    return format!(
                        "{{ let mut __v = ::std::vec::Vec::<{rt}>::new(); {} ::ouro_rt::List::<{rt}>::from_vec(__v) }}",
                        pushes.join(" ")
                    );
                }
                let vals: Vec<String> = items.iter().map(|i| self.expr(i)).collect();
                format!(
                    "::ouro_rt::List::<{rt}>::from_vec(::std::vec![{}])",
                    vals.join(", ")
                )
            }
            ExprKind::Spread(_) => unreachable!("a spread is only in a list literal"),
            ExprKind::Tuple(items) => {
                let vals: Vec<String> = items.iter().map(|i| self.expr(i)).collect();
                format!("({},)", vals.join(", "))
            }
            ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
                self.comprehension(e, elem, clauses)
            }
            ExprKind::Dict(items) => self.dict_literal(e, items),
            ExprKind::Index { base, index } => {
                let (elem, get) = match self.ty(base).clone() {
                    Type::List(elem) => {
                        let (b, i) = (self.expr(base), self.expr(index));
                        (elem, format!("::ouro_rt::List::get(&{b}, {i})"))
                    }
                    Type::Dict(_, v) => {
                        let (b, i) = (self.expr(base), self.expr(index));
                        (v, format!("::ouro_rt::Dict::get(&{b}, &{i})"))
                    }
                    _ => unreachable!("indexing a non-list reached codegen"),
                };
                self.absent_or(*elem, get)
            }
            ExprKind::Slice { base, lo, hi } => {
                let b = self.expr(base);
                let bound = |this: &mut Self, x: &Option<Box<Expr>>| match x {
                    Some(x) => format!("::std::option::Option::Some({})", this.expr(x)),
                    None => "::std::option::Option::None".to_string(),
                };
                let (lo, hi) = (bound(self, lo), bound(self, hi));
                let f = match self.ty(base) {
                    Type::Str => "str_slice",
                    _ => "list_slice",
                };
                format!("::ouro_rt::{f}(&{b}, {lo}, {hi})")
            }
            ExprKind::Error => {
                unreachable!("unsupported expression reached codegen")
            }
        }
    }

    /// `let v_a = v_a.clone(); ...` for each local used in `exprs` that is
    /// bound outside them and not at one of `exclude`: what a closure over
    /// `exprs` must own.
    pub(crate) fn captures(&self, exprs: &[&Expr], exclude: &[Span]) -> String {
        let mut ids: Vec<LocalId> = Vec::new();
        for e in exprs {
            local_uses(e, self.typed, &mut ids);
        }
        let inside = |span: Span| {
            exclude.contains(&span)
                || exprs
                    .iter()
                    .any(|e| e.span.start <= span.start && span.end <= e.span.end)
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

    /// `r_Record::f_name`: the Rust path of a method or property.
    pub(crate) fn method_path(&self, f: FuncId) -> String {
        let owner = self.typed.res.func_locs[f.0 as usize]
            .owner
            .expect("a method has an owner");
        let record = &self.typed.types[owner.0 as usize].name;
        let name = &self.typed.res.func_decl(self.module, f).name.name;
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
        let name = &self.typed.res.func_decl(self.module, f).name.name;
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
        func: &Expr,
        args: &[Arg],
    ) -> String {
        match kind {
            CallKind::Wrap(id) => {
                let built = self.expr(&args[0].value);
                self.checked_value(id, span, built)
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
            CallKind::Session(op, model) => self.session_call_code(op, model, span, func, args),
            CallKind::Query(op, model) => self.query_call_code(op, model, span, func, args),
            CallKind::ListMethod(m) => self.list_method(m, span, func, args),
            CallKind::StrMethod(m) => self.str_method(m, func, args),
            CallKind::DictMethod(m) => self.dict_method(m, func, args),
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
                    let field = match &a.name {
                        Some(n) => n.name.clone(),
                        None => {
                            let f = v.fields[positional].name.clone();
                            positional += 1;
                            f
                        }
                    };
                    let value = self.expr(&a.value);
                    let declared = &v.fields.iter().find(|f| f.name == field).unwrap().ty;
                    let value = conv(value, declared, &map, true, 0);
                    parts.push(format!("{}: {value}", mangle("v", &field)));
                }
                self.build_variant(id, i, &parts, &self.instance(span))
            }
            CallKind::Method { func: f, receiver } => {
                let args = &*self.with_defaults(span, args);
                let sig = self.typed.sigs[f.0 as usize].clone().unwrap();
                let callee = format!(
                    "{}{}",
                    self.method_path(f),
                    turbofish(&self.instance(span), self.typed)
                );
                let map: Vec<(TypeParamId, Type)> = sig
                    .tparams
                    .iter()
                    .zip(self.instance(span))
                    .map(|(p, t)| (p.id, t))
                    .collect();
                let ExprKind::Field { base, .. } = &func.kind else {
                    unreachable!("a method call's callee is a field access")
                };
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
                let name = &self.typed.res.func_decl(self.module, hook).name.name;
                let callee = format!(
                    "<{} as {}{}>::{}",
                    mangle("t", &tparam),
                    self.contract_trait(contract),
                    generics(&cargs, self.typed),
                    mangle("f", name)
                );
                let ExprKind::Field { base, .. } = &func.kind else {
                    unreachable!("a bound hook call's callee is a field access")
                };
                let skip = usize::from(receiver);
                let names: Vec<&str> = sig.params[skip..].iter().map(|p| p.name.as_str()).collect();
                let recv = receiver.then(|| self.expr(base));
                self.default_names_arg(span);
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
                let name = &self.typed.res.func_decl(self.module, hook).name.name;
                let ExprKind::Field { base, .. } = &func.kind else {
                    unreachable!("a hook call's callee is a field access")
                };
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
                let hook = &self.typed.res.func_decl(self.module, f).name.name;
                let m = self.typed.res.type_module(owner);
                let callee = item_path(self.typed, m, &mangle("j", &format!("{me}.{hook}")));
                let ExprKind::Field { base, .. } = &func.kind else {
                    unreachable!("a hook call's callee is a field access")
                };
                let recv = format!("&{}", self.expr(base));
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let v = self.ordered_call(&callee, Some(recv), &names, args, None);
                self.failing(span, v)
            }
            CallKind::Hook => {
                let ExprKind::Field { base, name } = &func.kind else {
                    unreachable!("a hook call's callee is a field access")
                };
                let Type::Named(cid, ..) = self.ty(base).clone() else {
                    unreachable!("a hook is called on a contract value")
                };
                let hook = self
                    .typed
                    .contract(cid)
                    .and_then(|c| c.hooks.iter().find(|h| h.name == name.name))
                    .expect("a checked hook exists");
                let sig = self.typed.sigs[hook.func.0 as usize].clone().unwrap();
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let t = self.fresh();
                let map = type_map(self.typed, self.ty(base));
                let decl: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
                let recv = self.expr(base);
                let call = self.ordered_call(
                    &format!("({t}.{})", mangle("w", &name.name)),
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
                    let name = &a.name.as_ref().expect("named field").name;
                    let i = info.fields.iter().position(|f| f.name == *name).unwrap();
                    given[i] = true;
                    let v = self.expr(&a.value);
                    let v = conv(v, &info.fields[i].ty, &map, true, 0);
                    parts.push(format!("{}: {v}", mangle("v", name)));
                }
                for (f, given) in info.fields.iter().zip(given) {
                    if !given {
                        let v = match self.router_site_number(id, span, &f.name) {
                            Some(n) => format!("({n}i64)"),
                            None => {
                                let default =
                                    f.default.as_ref().expect("a missing field has a default");
                                self.expr(default)
                            }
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
                let map = type_map(typed, self.ty(&args[0].value));
                let base = self.expr(&args[0].value);
                let mut parts = Vec::new();
                let mut given = vec![false; info.fields.len()];
                for a in &args[1..] {
                    let name = &a.name.as_ref().expect("named field").name;
                    let i = info.fields.iter().position(|f| f.name == *name).unwrap();
                    given[i] = true;
                    let v = self.expr(&a.value);
                    let v = conv(v, &info.fields[i].ty, &map, true, 0);
                    parts.push(format!("{}: {v}", mangle("v", name)));
                }
                for (f, given) in info.fields.iter().zip(given) {
                    if !given {
                        let n = mangle("v", &f.name);
                        parts.push(format!("{n}: {t}.0.{n}.clone()"));
                    }
                }
                for (slot, ..) in self.orm_slots(id) {
                    parts.push(format!("{slot}: {t}.0.{slot}.clone()"));
                }
                let built = self.build(id, &parts, &[]);
                let built = format!("{{ let {t} = {base}; {built} }}");
                self.checked_value(id, span, built)
            }
        }
    }

    pub(crate) fn builtin(&mut self, call: &Expr, b: Builtin, args: &[Arg]) -> String {
        match b {
            Builtin::Date => unreachable!("`Date(...)` reached codegen"),
            Builtin::DateTime => unreachable!("`DateTime(...)` reached codegen"),
            Builtin::Print => {
                let vals: Vec<String> = args
                    .iter()
                    .map(|a| format!("&{} as &dyn ::ouro_rt::Show", self.expr(&a.value)))
                    .collect();
                format!("::ouro_rt::print(&[{}])", vals.join(", "))
            }
            Builtin::Int => {
                let v = self.expr(&args[0].value);
                format!("::ouro_rt::float_to_int({v}, {})", self.loc(call.span))
            }
            Builtin::Float => {
                let v = self.expr(&args[0].value);
                format!("({v} as f64)")
            }
            Builtin::Str => {
                let v = self.expr(&args[0].value);
                format!("::ouro_rt::to_str(&{v})")
            }
            Builtin::CheckedAdd
            | Builtin::CheckedSub
            | Builtin::CheckedMul
            | Builtin::CheckedDiv
            | Builtin::CheckedMod => {
                let callee = format!("::ouro_rt::{}", b.name());
                self.ordered_call(&callee, None, &["a", "b"], args, None)
            }
            Builtin::CheckedPow => {
                self.ordered_call("::ouro_rt::checked_pow", None, &["base", "exp"], args, None)
            }
            Builtin::Exp => self.ordered_call("f64::exp", None, &["x"], args, None),
            Builtin::Log => self.ordered_call("f64::ln", None, &["x"], args, None),
            Builtin::FullMatch => {
                let callee = format!(
                    "(|s: ::ouro_rt::Str, p: ::ouro_rt::Str| ::ouro_rt::full_match(&s, &p, {}))",
                    self.loc(call.span)
                );
                self.ordered_call(&callee, None, &["s", "pattern"], args, None)
            }
            Builtin::HostDefinition => self.ordered_call(
                "(|n| crate::__from_node(::ouro_rt::macros::definition(crate::__to_node(&n))))",
                None,
                &["name"],
                args,
                None,
            ),
            Builtin::Collect => self.ordered_call(
                "(|t, i| ::ouro_rt::macros::collect(crate::__Quote::node(&t), crate::__Quote::node(&i)))",
                None,
                &["target", "item"],
                args,
                None,
            ),
            Builtin::Now => self.ordered_call("::ouro_rt::DateTime::now", None, &[], args, None),
            Builtin::ParseInt => {
                self.ordered_call("::ouro_rt::parse_int", None, &["s"], args, None)
            }
            Builtin::Len => {
                let v = self.expr(&args[0].value);
                match self.ty(&args[0].value) {
                    Type::Str => format!("::ouro_rt::str_len(&{v})"),
                    Type::Dict(..) => format!("::ouro_rt::Dict::len(&{v})"),
                    _ => format!("::ouro_rt::List::len(&{v})"),
                }
            }
            Builtin::Sum => {
                let v = self.expr(&args[0].value);
                match self.ty(call) {
                    Type::Int => format!("::ouro_rt::sum_int(&{v}, {})", self.loc(call.span)),
                    _ => format!("::ouro_rt::sum_float(&{v})"),
                }
            }
            Builtin::Max | Builtin::Min if args.len() == 2 => {
                let a = self.expr(&args[0].value);
                let c = self.expr(&args[1].value);
                format!("::ouro_rt::{}2({a}, {c})", b.name())
            }
            Builtin::Max | Builtin::Min => {
                let v = self.expr(&args[0].value);
                format!("::ouro_rt::{}(&{v})", b.name())
            }
            Builtin::Range => {
                let vals: Vec<String> = args.iter().map(|a| self.expr(&a.value)).collect();
                match vals.as_slice() {
                    [stop] => format!("::ouro_rt::range(0i64, {stop})"),
                    [start, stop] => format!("::ouro_rt::range({start}, {stop})"),
                    _ => unreachable!("`range` with {} arguments reached codegen", vals.len()),
                }
            }
            Builtin::Bool => unreachable!("`bool(...)` reached codegen"),
            Builtin::Replace => unreachable!("`replace` is a special call"),
        }
    }
}
