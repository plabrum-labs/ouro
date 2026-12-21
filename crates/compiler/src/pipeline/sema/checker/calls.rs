use super::*;
use crate::constructs::strings::habits;
use crate::pipeline::sema::known::Known;

impl Checker<'_> {
    // ----- calls ----------------------------------------------------------

    pub(crate) fn call(&mut self, call: v::Expr, func: v::Expr, args: &[v::Arg]) -> Type {
        let t = self.call_inner(call, func, args);
        self.check_plain_lend(call, func);
        self.note_call_raises(call, func);
        t
    }

    pub(crate) fn call_inner(&mut self, call: v::Expr, func: v::Expr, args: &[v::Arg]) -> Type {
        let hint = self.cur_hint.take();
        if let v::Expr::Attr(a) = func {
            if !self.typed.res.uses.contains_key(&func.span()) {
                self.cur_hint = hint;
                return self.method_call(call, func, a.base(), a.name(), args);
            }
        }
        let target = match func {
            v::Expr::Name(_) | v::Expr::Attr(_) => self.typed.res.uses.get(&func.span()).copied(),
            _ => None,
        };
        match target {
            Some(Res::Type(id)) => {
                self.typed.expr_types.insert(func.span(), Type::Error);
                self.type_call(call, id, args, hint)
            }
            Some(Res::Ctor(id, i)) => {
                self.typed.expr_types.insert(func.span(), Type::Error);
                let v::Expr::Name(ident) = func else {
                    unreachable!("an unqualified constructor is a name")
                };
                self.variant_call(call, id, ident, args, hint, Some(i))
            }
            Some(Res::Func(id)) => {
                self.typed.expr_types.insert(func.span(), Type::Error);
                self.note_lib_call(call.span(), id);
                let module = self.tree;
                let decl = self.typed.res.func_parts(module, id);
                if decl.kind() == Kind::Macro {
                    self.macro_called(call, decl);
                    return Type::Error;
                }
                match self.typed.sigs[id.0 as usize].clone() {
                    Some(sig) if !sig.tparams.is_empty() => {
                        let (ret, params) = (sig.ret.clone(), sig.params.clone());
                        self.generic_call(
                            call,
                            decl.name(),
                            &sig,
                            &params,
                            &ret,
                            args,
                            hint.as_ref(),
                        )
                    }
                    Some(sig) => {
                        self.args(
                            call,
                            decl.name().text(),
                            Some(decl.name().span()),
                            &sig.params,
                            args,
                            &mut None,
                        );
                        sig.ret
                    }
                    None => {
                        self.synth_args(args);
                        Type::Error
                    }
                }
            }
            Some(Res::Builtin(b)) => {
                self.typed.expr_types.insert(func.span(), Type::Error);
                self.builtin_call(call, b, args)
            }
            Some(Res::Value(f)) => {
                let t = self.value_type(f);
                self.typed.expr_types.insert(func.span(), t.clone());
                self.call_typed(call, func, t.clone(), args, |c| {
                    format!("{} is `{t}`, not a function", c.describe(func))
                })
            }
            Some(Res::Local(_)) => {
                let t = self.synth(func);
                self.call_typed(call, func, t.clone(), args, |c| {
                    format!("{} is `{t}`, not a function", c.describe(func))
                })
            }
            None => {
                let t = self.synth(func);
                self.call_typed(call, func, t.clone(), args, |_| {
                    format!("{} value can't be called", article(&t))
                })
            }
        }
    }

    // ----- generic inference ----------------------------------------------

    /// A call of a generic function or method: infer its type parameters
    /// from the arguments (and the expected type `hint`), record them for
    /// codegen and return the instantiated result type. `params` and `ret`
    /// are `sig`'s, with the owner's type arguments already put in.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn generic_call(
        &mut self,
        call: v::Expr,
        name: v::Name,
        sig: &FuncSig,
        params: &[ParamSig],
        ret: &Type,
        args: &[v::Arg],
        hint: Option<&Type>,
    ) -> Type {
        let mut inf = Infer::new(sig.tparams.clone());
        if let Some(h) = hint {
            inf.seed(ret, h);
        }
        self.args(
            call,
            name.text(),
            Some(name.span()),
            params,
            args,
            &mut Some(&mut inf),
        );
        let Some(targs) = self.finish_infer(inf, call, name.text()) else {
            return Type::Error;
        };
        let map: Vec<(TypeParamId, Type)> = sig
            .tparams
            .iter()
            .zip(&targs)
            .map(|(p, t)| (p.id, t.clone()))
            .collect();
        if ret.collapses(&map) || params.iter().any(|p| p.ty.collapses(&map)) {
            let shown: Vec<String> = sig
                .tparams
                .iter()
                .zip(&targs)
                .map(|(p, t)| format!("`{}` = `{t}`", p.name))
                .collect();
            self.err(
                Diagnostic::error(
                    call.span(),
                    format!("`{}` can't be used with {}", name.text(), shown.join(", ")),
                )
                .with_label(name.span(), "its signature has a type that would hold an optional inside an optional, or the same union member twice")
                .with_note("use a type argument that isn't optional and isn't already a member, or put the optional in the function's own result"),
            );
        }
        self.inferred_error_args(name.text(), sig, &targs, call, args);
        self.typed.instances.insert(call.span(), targs);
        ret.subst(&map)
    }

    /// Add "use `.value`" to a diagnostic about a wrapping record used where
    /// only its base would do.
    pub(crate) fn with_value_note(&self, d: Diagnostic, e: v::Expr, t: &Type) -> Diagnostic {
        match t.without_none() {
            Type::Named(id, name, args) => match self.typed.base_at(*id, args) {
                Some(base) if !base.is_error() && !self.typed.is_value_type(*id) => {
                    d.with_note(format!(
                        "`{name}` is a distinct type; use its `{base}` with `{}.value`",
                        self.short(e, "...")
                    ))
                }
                _ => d,
            },
            _ => d,
        }
    }

    /// `Named(id, name, [T, U, ...])`: the type of the declaration inside
    /// its own definition.
    pub(crate) fn generic_self(&self, id: DefId, name: &str, tparams: &[TypeParamInfo]) -> Type {
        Type::Named(
            id,
            name.into(),
            tparams
                .iter()
                .map(|p| Type::Param(p.id, p.name.as_str().into()))
                .collect(),
        )
    }

    /// Whether the record or enum `id` is declared `implements Eq`.
    pub(crate) fn declared_eq(&self, id: DefId) -> bool {
        self.typed.record(id).is_some_and(|r| r.eq)
            || self.typed.enum_info(id).is_some_and(|e| e.eq)
    }

    /// `x.name` reads a private member of record `id` from another file.
    pub(crate) fn private_member(&mut self, id: DefId, name: v::Name, what: &str) {
        let info = &self.typed.types[id.0 as usize];
        let d = Diagnostic::error(
            name.span(),
            format!("`{}` is a private {what} of `{}`", name.text(), info.name),
        )
        .with_label(info.span, format!("`{}` is declared here", info.name))
        .with_note("a `private` member can only be used in the file that declares its record");
        self.err(d);
    }

    /// "`R` has no field `x`", with a suggestion and the record's
    /// declaration.
    pub(crate) fn no_member(&mut self, name: v::Name, id: DefId, what: &str) {
        let info = &self.typed.types[id.0 as usize];
        let record = self.typed.any_record(id).expect("a record");
        if self.typed.is_value_type(id) {
            let t = Type::Named(id, info.name.as_str().into(), Vec::new());
            let mut d = Diagnostic::error(
                name.span(),
                format!("{} has no {what} `{}`", article(&t), name.text()),
            );
            let methods = record.funcs.iter().map(|(n, _)| n.as_str());
            if let Some(s) = did_you_mean(name.text(), methods) {
                d = d.with_note(format!("did you mean `{s}`?"));
            } else if let Some(note) =
                habits::member_note(self.typed.is_str(&t).then_some(Known::Str), name.text())
            {
                d = d.with_note(note);
            } else if name.text() == "len" {
                d = d.with_note(builtin_method_note(&t, name.text()));
            }
            self.err(d);
            return;
        }
        let wrapped = record.base.as_ref().map(|_| "value");
        let candidates = record
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .chain(wrapped)
            .chain(record.funcs.iter().map(|(n, _)| n.as_str()));
        let mut d = Diagnostic::error(
            name.span(),
            format!("`{}` has no {what} `{}`", info.name, name.text()),
        )
        .with_label(info.span, format!("`{}` is declared here", info.name));
        if let Some(s) = did_you_mean(name.text(), candidates) {
            d = d.with_note(format!("did you mean `{s}`?"));
        } else if let Some(base) = &record.base {
            d = d.with_note(format!(
                "`{}` wraps one `{base}`; read it with `.value`",
                info.name
            ));
        }
        self.err(d);
    }

    /// `x.m(args)` or `Record.m(x, args)`.
    pub(crate) fn method_call(
        &mut self,
        call: v::Expr,
        callee: v::Expr,
        base: v::Expr,
        name: v::Name,
        args: &[v::Arg],
    ) -> Type {
        self.typed.expr_types.insert(callee.span(), Type::Error);
        let call_hint = self.cur_hint.take();
        let n = name.text();
        let sb = strip_parens(base);
        if let (v::Expr::Name(_), Some(Res::Builtin(Builtin::Date))) =
            (sb, self.typed.res.uses.get(&sb.span()))
        {
            self.typed.expr_types.insert(base.span(), Type::Error);
            if n != "of" {
                self.err(
                    Diagnostic::error(name.span(), format!("`Date` has no function `{n}`"))
                        .with_note("make a date with `Date.of(year, month, day)`"),
                );
                self.synth_args(args);
                return Type::Error;
            }
            let int = self.typed.int();
            let part = |n: &str| ParamSig {
                name: n.into(),
                span: None,
                ty: int.clone(),
            };
            self.typed.calls.insert(call.span(), CallKind::DateOf);
            self.args(
                call,
                "Date.of",
                None,
                &[part("year"), part("month"), part("day")],
                args,
                &mut None,
            );
            return optional(Type::Date);
        }
        if let (v::Expr::Name(_), Some(Res::Builtin(Builtin::DateTime))) =
            (sb, self.typed.res.uses.get(&sb.span()))
        {
            self.typed.expr_types.insert(base.span(), Type::Error);
            if n != "of" {
                self.err(
                    Diagnostic::error(name.span(), format!("`DateTime` has no function `{n}`"))
                        .with_note("make a date-time with `DateTime.of(year, month, day, hour, minute, second, offset_minutes)`"),
                );
                self.synth_args(args);
                return Type::Error;
            }
            let int = self.typed.int();
            let part = |n: &str| ParamSig {
                name: n.into(),
                span: None,
                ty: int.clone(),
            };
            self.typed.calls.insert(call.span(), CallKind::DateTimeOf);
            self.args(
                call,
                "DateTime.of",
                None,
                &[
                    part("year"),
                    part("month"),
                    part("day"),
                    part("hour"),
                    part("minute"),
                    part("second"),
                    part("offset_minutes"),
                ],
                args,
                &mut None,
            );
            return optional(Type::DateTime);
        }
        if let v::Expr::Name(tn) = sb {
            let tn = tn.text();
            if !self.typed.res.uses.contains_key(&sb.span()) {
                if let Some((_, pty)) = self.tparams.iter().rev().find(|(n, _)| n == tn) {
                    let pty = pty.clone();
                    self.typed.expr_types.insert(base.span(), Type::Error);
                    return self.bound_hook_call(call, base, name, args, &pty, false);
                }
            }
        }
        // `Record.m(x, ...)`: the receiver is the first argument.
        let on_type = match strip_parens(base) {
            v::Expr::Name(_) => match self.typed.res.uses.get(&strip_parens(base).span()) {
                // An implementation, a contract or `Self` is a value here.
                Some(Res::Type(id))
                    if self.typed.imp(*id).is_none() && self.typed.contract(*id).is_none() =>
                {
                    Some(*id)
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(id) = on_type {
            if self.typed.enum_info(id).is_some() && self.typed.member_func(id, n).is_none() {
                self.typed.expr_types.insert(base.span(), Type::Error);
                return self.variant_call(call, id, name, args, call_hint, None);
            }
        }
        let mut inst: Vec<Type> = Vec::new();
        let (id, receiver) = match on_type {
            Some(id) => {
                self.typed.expr_types.insert(base.span(), Type::Error);
                (id, false)
            }
            None => {
                let bt = self.synth(base);
                if matches!(bt, Type::List(_)) && n == "sorted" && self.sorted_with_arguments(args)
                {
                    return Type::Error;
                }
                if matches!(bt, Type::Dict(..)) && n == "get" && self.get_with_default(args) {
                    return Type::Error;
                }
                let own = self
                    .typed
                    .decl_of(&bt)
                    .is_some_and(|(id, _)| self.typed.member_func(id, n).is_some());
                if !own {
                    if let Some(t) = self.ext_hook_call(call, base, name, args, &bt) {
                        return t;
                    }
                }
                match &bt {
                    Type::Error => {
                        self.synth_args(args);
                        return Type::Error;
                    }
                    Type::List(elem) => match self.typed.res.known(Known::List) {
                        Some(id) if self.typed.member_func(id, n).is_some() => {
                            inst = vec![(**elem).clone()];
                            (id, true)
                        }
                        _ => {
                            let bt = bt.clone();
                            self.no_list_method(call, name, args, &bt);
                            return Type::Error;
                        }
                    },
                    Type::Dict(k, _) => match self.typed.res.known(Known::Dict) {
                        Some(id) if self.typed.member_func(id, n).is_some() => {
                            if !matches!(n, "keys" | "values" | "items") {
                                let k = (**k).clone();
                                self.require_key(name.span(), &k);
                            }
                            let Type::Dict(k, v) = &bt else {
                                unreachable!()
                            };
                            inst = vec![(**k).clone(), (**v).clone()];
                            (id, true)
                        }
                        _ => {
                            let bt = bt.clone();
                            self.no_dict_method(name, args, &bt);
                            return Type::Error;
                        }
                    },
                    Type::Optional(inner) if matches!(**inner, Type::Dict(..)) => {
                        self.might_be_none(base, &bt);
                        self.synth_args(args);
                        return Type::Error;
                    }
                    Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                        self.might_be_none(base, &bt);
                        self.synth_args(args);
                        return Type::Error;
                    }
                    Type::Param(..) => {
                        return self.bound_hook_call(call, base, name, args, &bt, true);
                    }
                    Type::Named(id, _, targs) if self.typed.contract(*id).is_some() => {
                        let (id, targs) = (*id, targs.clone());
                        return self.hook_call(call, base, name, args, id, &targs);
                    }
                    Type::Named(id, _, targs)
                        if self.typed.any_record(*id).is_some()
                            || self.typed.member_func(*id, n).is_some() =>
                    {
                        inst = targs.clone();
                        (*id, true)
                    }
                    Type::Optional(inner) if matches!(**inner, Type::Named(..)) => {
                        self.might_be_none(base, &bt);
                        self.synth_args(args);
                        return Type::Error;
                    }
                    _ => {
                        let mut d = Diagnostic::error(
                            name.span(),
                            format!("{} has no method `{n}`", article(&bt)),
                        );
                        let builtin_type =
                            matches!(bt, Type::Date | Type::DateTime | Type::Tuple(_));
                        if builtin_type {
                            d = d.with_note(
                                habits::member_note(None, n)
                                    .unwrap_or_else(|| builtin_method_note(&bt, n)),
                            );
                        }
                        self.err(d);
                        self.synth_args(args);
                        return Type::Error;
                    }
                }
            }
        };
        let tname = self.typed.types[id.0 as usize].name.clone();
        if self.typed.wrapped_base(id).is_some() && n == "value" {
            let b = if receiver {
                self.short(base, "x")
            } else {
                "x".to_string()
            };
            self.err(Diagnostic::error(
                call.span(),
                format!("`value` is the value `{tname}` wraps; read it without parentheses, as in `{b}.value`"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        let record = self.typed.any_record(id);
        if record.is_none() && self.typed.enum_info(id).is_none() {
            self.err(Diagnostic::error(
                name.span(),
                format!("the type alias `{tname}` has no methods"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        if let Some(i) = record.and_then(|r| r.fields.iter().position(|f| f.name == *n)) {
            self.typed
                .member_refs
                .insert(name.span(), MemberRef::Field(id, i));
            // A field holding a function is called like one.
            if receiver {
                let map = self.typed.types[id.0 as usize].instance(&inst);
                let fty = self.typed.record(id).unwrap().fields[i].ty.subst(&map);
                if matches!(fty.without_none(), Type::Fn { .. }) {
                    if self.typed.record(id).unwrap().fields[i].private
                        && !self.in_file_of(id, name.span())
                    {
                        self.private_member(id, name, "field");
                    }
                    self.typed
                        .accesses
                        .insert(callee.span(), Access::Field(id, i));
                    let t = self.narrowed(callee).unwrap_or(fty);
                    self.typed.expr_types.insert(callee.span(), t.clone());
                    return self.call_typed(call, callee, t.clone(), args, |_| {
                        format!("`{n}` is `{t}`, not a function")
                    });
                }
            }
            let b = self.short(base, "x");
            let read = if receiver {
                format!("; read it without parentheses: `{b}.{n}`")
            } else {
                String::new()
            };
            self.err(Diagnostic::error(
                name.span(),
                format!("`{n}` is a field of `{tname}`, not a method{read}"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        let Some(f) = self.typed.member_func(id, n) else {
            self.no_member(name, id, "method");
            self.synth_args(args);
            return Type::Error;
        };
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Func(f));
        if receiver && self.typed.res.known(Known::Str) == Some(id) {
            let want = self.typed.sigs[f.0 as usize]
                .as_ref()
                .map_or(0, |s| s.params.len().saturating_sub(1));
            if let Some(t) = self.str_call_habit(call, n, want, args) {
                return t;
            }
        }
        let decl = self.typed.res.func_parts(self.tree, f);
        if decl.private().is_some() && !self.in_file_of(id, name.span()) {
            self.private_member(id, name, "method");
        }
        if decl.kind() == Kind::Property {
            let b = if receiver {
                self.short(base, "x")
            } else {
                "x".to_string()
            };
            self.err(Diagnostic::error(
                call.span(),
                format!("`{n}` is a property; read it without parentheses, as in `{b}.{n}`"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            self.synth_args(args);
            return Type::Error;
        };
        if receiver && sig.params.first().is_none_or(|p| p.name != "self") {
            self.err(
                Diagnostic::error(
                    name.span(),
                    format!("`{n}` takes no `self`, so it can't be called on a value"),
                )
                .with_note(format!("call it on the record: `{tname}.{n}(...)`")),
            );
            self.synth_args(args);
            return Type::Error;
        }
        self.typed
            .calls
            .insert(call.span(), CallKind::Method { func: f, receiver });
        if !receiver && inst.is_empty() {
            if let Some(h) = &call_hint {
                inst = self.targs_from_hint(id, &sig.ret, h);
            }
            let params = self.typed.types[id.0 as usize].params.clone();
            let own = self
                .typed
                .res
                .modules
                .iter()
                .any(|m| m.library && m.file == call.span().file);
            if !own
                && inst.is_empty()
                && !params.is_empty()
                && Infer::new(params).mentions(&sig.ret)
            {
                self.err(
                    Diagnostic::error(call.span(), format!("can't tell which `{tname}` to {n}"))
                        .with_note(format!(
                            "annotate the result, as in `x: {tname}[int] = {tname}.{n}(...)`"
                        )),
                );
                self.synth_args(args);
                return Type::Error;
            }
        }
        let fname = format!("{tname}.{n}");
        let map = self.typed.types[id.0 as usize].instance(&inst);
        if receiver && !map.is_empty() {
            self.typed.owner_instances.insert(name.span(), map.clone());
        }
        let all: Vec<ParamSig> = sig
            .params
            .iter()
            .map(|p| ParamSig {
                ty: p.ty.subst(&map),
                ..p.clone()
            })
            .collect();
        let params = if receiver { &all[1..] } else { &all[..] };
        self.contract_args_hold(name, id, &inst);
        if !sig.tparams.is_empty() {
            let ret = sig.ret.subst(&map);
            return self.generic_call(
                call,
                decl.name(),
                &sig,
                params,
                &ret,
                args,
                call_hint.as_ref(),
            );
        }
        self.args(
            call,
            &fname,
            Some(decl.name().span()),
            params,
            args,
            &mut None,
        );
        sig.ret.subst(&map)
    }

    /// The type arguments of generic record `id` that make `ret` (a static
    /// method's result) the expected type `hint`: `p: Page[User] =
    /// Page.decode(text)`. Empty when `hint` doesn't settle them.
    fn targs_from_hint(&self, id: DefId, ret: &Type, hint: &Type) -> Vec<Type> {
        let params = self.typed.types[id.0 as usize].params.clone();
        if params.is_empty() {
            return Vec::new();
        }
        let mut inf = Infer::new(params.clone());
        inf.seed(ret, hint);
        let map = inf.map();
        let found: Vec<Type> = params
            .iter()
            .filter_map(|p| map.iter().find(|(q, _)| *q == p.id).map(|(_, t)| t.clone()))
            .collect();
        if found.len() == params.len() {
            found
        } else {
            Vec::new()
        }
    }

    /// `Record(field=...)`, `Wrapper(value)`, or a type alias (an error).
    pub(crate) fn type_call(
        &mut self,
        call: v::Expr,
        id: DefId,
        args: &[v::Arg],
        hint: Option<Type>,
    ) -> Type {
        let info = self.typed.types[id.0 as usize].clone();
        if self.typed.is_value_type(id) {
            return self.convert_call(call, &info.name, id, args);
        }
        match &info.kind {
            TypeKind::Record(record @ RecordInfo { base: None, .. }) => {
                self.typed
                    .calls
                    .insert(call.span(), CallKind::Construct(id));
                self.checked_build(call, id);
                if info.params.is_empty() {
                    self.record_args(call, id, &info.name, record, args, true, &mut None);
                    return Type::Named(id, info.name.as_str().into(), Vec::new());
                }
                let self_ty = self.generic_self(id, &info.name, &info.params);
                let mut inf = Infer::new(info.params.clone());
                if let Some(h) = &hint {
                    inf.seed(&self_ty, h);
                }
                self.record_args(
                    call,
                    id,
                    &info.name,
                    record,
                    args,
                    true,
                    &mut Some(&mut inf),
                );
                match self.finish_infer(inf, call, &info.name) {
                    Some(targs) => {
                        let map = info.instance(&targs);
                        self.typed.instances.insert(call.span(), targs);
                        self_ty.subst(&map)
                    }
                    None => Type::Error,
                }
            }
            TypeKind::Enum(e) => {
                self.synth_args(args);
                let cases: Vec<&str> = e.variants.iter().map(|v| v.name.as_str()).collect();
                let example = cases.first().copied().unwrap_or("Case");
                self.err(
                    Diagnostic::error(
                        call.span(),
                        format!("`{}` is an enum, so it can't be called", info.name),
                    )
                    .with_note(format!(
                        "construct one of its cases, as in `{}.{example}`",
                        info.name
                    )),
                );
                Type::Error
            }
            TypeKind::Record(RecordInfo {
                base: Some(base), ..
            }) if base.is_error() => {
                self.synth_args(args);
                Type::Named(id, info.name.as_str().into(), Vec::new())
            }
            TypeKind::Record(RecordInfo {
                base: Some(base), ..
            }) => {
                self.typed.calls.insert(call.span(), CallKind::Wrap(id));
                self.checked_build(call, id);
                let param = ParamSig {
                    name: "value".into(),
                    span: None,
                    ty: base.clone(),
                };
                if info.params.is_empty() {
                    self.args(call, &info.name, Some(info.span), &[param], args, &mut None);
                    return Type::Named(id, info.name.as_str().into(), Vec::new());
                }
                let self_ty = self.generic_self(id, &info.name, &info.params);
                let mut inf = Infer::new(info.params.clone());
                if let Some(h) = &hint {
                    inf.seed(&self_ty, h);
                }
                self.args(
                    call,
                    &info.name,
                    Some(info.span),
                    &[param],
                    args,
                    &mut Some(&mut inf),
                );
                match self.finish_infer(inf, call, &info.name) {
                    Some(targs) => {
                        let map = info.instance(&targs);
                        self.typed.instances.insert(call.span(), targs);
                        self_ty.subst(&map)
                    }
                    None => Type::Error,
                }
            }
            TypeKind::Alias { target } => {
                self.synth_args(args);
                if !target.is_error() {
                    self.err(Diagnostic::error(
                        call.span(),
                        format!(
                            "`{}` is a type alias for `{target}`, so it can't be called",
                            info.name
                        ),
                    ));
                }
                Type::Error
            }
            TypeKind::Contract(_) | TypeKind::Impl(_) => {
                self.synth_args(args);
                let what = if matches!(info.kind, TypeKind::Contract(_)) {
                    "a contract"
                } else {
                    "an implementation"
                };
                self.err(
                    Diagnostic::error(
                        call.span(),
                        format!("`{}` is {what}, so it can't be called", info.name),
                    )
                    .with_note("call one of its hooks, as in `X.hook(...)`"),
                );
                Type::Error
            }
        }
    }
}
