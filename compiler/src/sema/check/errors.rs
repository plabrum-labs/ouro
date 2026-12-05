//! Typed errors: `raises` clauses, `raise`, `try`/`except`, and where the
//! errors of a call go. See `docs/decisions.md` ("Errors").

use super::*;

/// One error that can leave a site: a failing call or a `raise`.
#[derive(Clone, Debug)]
pub(super) struct Raised {
    pub ty: Type,
    pub site: Span,
    /// The callee as written; `None` for a `raise`.
    pub callee: Option<String>,
    /// Set when a `try` handled only some values of the type.
    pub partial: Option<String>,
}

/// Polymorphic recursion (`f[T]` calling `f([x])`) instantiates ever
/// deeper types; instantiations past this depth aren't followed, so the
/// search for closed error types ends. Rust can't build such programs anyway.
const MAX_ERROR_DEPTH: usize = 32;

enum NotError {
    /// A type parameter that doesn't stand for an error type.
    Param,
    /// A record that wraps one value (`record InvoiceId(str)`).
    Wrapper,
    Other,
}

impl Checker<'_> {
    fn tname(&self, t: &Type) -> String {
        t.to_string()
    }

    /// The declared name of a type declaration.
    fn decl_name(&self, t: DefId) -> String {
        self.typed.types[t.0 as usize].name.clone()
    }

    /// "`A`", "`A` and `B`", "`A`, `B` and `C`" (`conj` is "and" or "or").
    pub(super) fn ticks(&self, ts: &[Type], conj: &str) -> String {
        let names: Vec<String> = ts.iter().map(|t| format!("`{}`", self.tname(t))).collect();
        match names.split_last() {
            None => String::new(),
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} {conj} {last}", rest.join(", ")),
        }
    }

    pub(super) fn bar(&self, ts: &[Type]) -> String {
        ts.iter()
            .map(|t| self.tname(t))
            .collect::<Vec<_>>()
            .join(" | ")
    }

    fn error_type_of(&self, t: &Type) -> Result<Type, NotError> {
        match t {
            Type::Param(id, _) => {
                if self.typed.error_params.contains(id) {
                    Ok(t.clone())
                } else {
                    Err(NotError::Param)
                }
            }
            Type::Named(id, _, targs) => {
                let info = &self.typed.types[id.0 as usize];
                match &info.kind {
                    TypeKind::Record(r) if r.base.is_some() => Err(NotError::Wrapper),
                    TypeKind::Record(_) | TypeKind::Enum(_) => {
                        if targs.len() != info.params.len() {
                            Err(NotError::Other)
                        } else {
                            Ok(t.clone())
                        }
                    }
                    _ => Err(NotError::Other),
                }
            }
            _ => Err(NotError::Other),
        }
    }

    fn not_an_error(&mut self, span: Span, t: &Type, why: NotError) {
        let mut d = Diagnostic::error(span, format!("`{t}` can't be raised"));
        d = match why {
            NotError::Param => d.with_primary_label(format!("this is `{t}`")).with_note(format!(
                "a type parameter can be raised only when the signature lists it in `raises`, as in `def f[T](x: T) -> None raises {t}:`"
            )),
            NotError::Wrapper => d
                .with_primary_label(format!("this is `{t}`"))
                .with_note("a record that wraps one value can't be an error; declare an error with fields, for example a `record ParseError` with a `message: str` field"),
            NotError::Other => d
                .with_primary_label(format!("this is `{t}`"))
                .with_note("an error is a value of a `record` or `enum` type you declare, for example a `record ParseError` with a `message: str` field"),
        };
        self.err(d);
    }

    /// The error types of a `raises` clause, with each type's span.
    pub(super) fn lower_raises(&mut self, r: &Raises, quiet: bool) -> (Vec<Type>, Vec<Span>) {
        let mut out: Vec<Type> = Vec::new();
        let mut spans = Vec::new();
        for te in &r.types {
            let t = self.lower(te, quiet);
            if t.is_error() {
                continue;
            }
            // A type parameter in `raises` is an error parameter by being
            // there (see `error_params`).
            let checked = match &t {
                Type::Param(..) => Ok(t.clone()),
                _ => self.error_type_of(&t),
            };
            match checked {
                Ok(id) => {
                    if out.contains(&id) {
                        self.err(Diagnostic::error(
                            te.span,
                            format!("`{t}` is listed twice in `raises`"),
                        ));
                        continue;
                    }
                    self.note_error(&id);
                    out.push(id);
                    spans.push(te.span);
                }
                Err(why) => {
                    if !quiet {
                        self.not_an_error(te.span, &t, why);
                    }
                }
            }
        }
        (out, spans)
    }

    /// The `raises` of a `def` or `property` (not a hook).
    pub(super) fn def_raises(
        &mut self,
        i: usize,
        decl: &Decl,
        quiet: bool,
    ) -> (Vec<Type>, Vec<Span>, Option<Span>) {
        let Some(r) = &decl.raises else {
            return (Vec::new(), Vec::new(), None);
        };
        if decl.head == DeclHead::Property {
            self.err(
                Diagnostic::error(r.span, "a property can't raise")
                    .with_note("make it a method: `def name(self) -> T raises E:`"),
            );
            return (Vec::new(), Vec::new(), None);
        }
        if self.typed.res.main_func() == Some(FuncId(i as u32)) {
            self.err(
                Diagnostic::error(r.span, "`main` can't raise")
                    .with_primary_label("remove this")
                    .with_note("there is nothing above `main` to handle an error; catch it inside `main` with `try`/`except`"),
            );
            return (Vec::new(), Vec::new(), None);
        }
        let (t, s) = self.lower_raises(r, quiet);
        (t, s, Some(r.span))
    }

    /// The `raises` of a hook as written.
    pub(super) fn hook_raises(
        &mut self,
        decl: &Decl,
        quiet: bool,
    ) -> (Vec<Type>, Vec<Span>, Option<Span>) {
        match &decl.raises {
            Some(r) => {
                let (t, s) = self.lower_raises(r, quiet);
                (t, s, Some(r.span))
            }
            None => (Vec::new(), Vec::new(), None),
        }
    }

    /// An implementation's hook can raise only what the contract's does.
    pub(super) fn check_hook_raises(
        &mut self,
        cty: &Type,
        decl: &Decl,
        hook_func: FuncId,
        map: &[(TypeParamId, Type)],
        raises: &[Type],
        spans: &[Span],
    ) {
        let Some(hsig) = self.typed.sigs[hook_func.0 as usize].clone() else {
            return;
        };
        let hook_decl = self.typed.res.func_decl(self.module, hook_func);
        let x = self.current_impl_name(decl);
        let c = match cty {
            Type::Named(_, n, _) => n.to_string(),
            _ => cty.to_string(),
        };
        let hook = &decl.name.name;
        let want = subst_raises(&hsig.raises, map);
        for (t, sp) in raises.iter().zip(spans) {
            if want.contains(t) {
                continue;
            }
            let n = self.tname(t);
            let mut d = Diagnostic::error(
                *sp,
                format!("`{x}.{hook}` can raise `{n}`, which `{c}.{hook}` doesn't declare"),
            )
            .with_label(
                hook_decl.name.span,
                format!("`{c}.{hook}` is declared here"),
            )
            .with_note("an implementation can raise only what its contract's hook declares");
            if hsig.raises.iter().any(|r| !r.is_closed()) {
                let only = if want.is_empty() {
                    "nothing".to_string()
                } else {
                    format!("only {}", self.ticks(&want, "or"))
                };
                d = d.with_note(format!(
                    "`{c}.{hook}` raises `{}`, and `{x}` implements `{cty}`, so it can raise {only}",
                    self.bar(&hsig.raises)
                ));
            }
            self.err(d);
        }
    }

    fn current_impl_name(&self, decl: &Decl) -> String {
        for (i, loc) in self.typed.res.func_locs.iter().enumerate() {
            let d = self.typed.res.func_decl(self.module, FuncId(i as u32));
            if std::ptr::eq(d, decl) {
                if let Some(o) = loc.owner {
                    return self.decl_name(o);
                }
            }
        }
        String::new()
    }

    // ----- error parameters -----------------------------------------------

    /// Find the type parameters that stand for an error type: members of a
    /// `raises` clause, and parameters passed where a type uses its own
    /// parameter as an error type (`Rule[S, E]`), to a fixpoint. Then check
    /// the arguments seen so far.
    pub(super) fn error_params(&mut self) {
        let mut found: HashSet<TypeParamId> = HashSet::new();
        let mut all: Vec<Type> = Vec::new();
        for sig in self.typed.sigs.iter().flatten() {
            for t in &sig.raises {
                if let Type::Param(id, _) = t {
                    found.insert(*id);
                }
            }
            all.extend(sig.params.iter().map(|p| p.ty.clone()));
            all.push(sig.ret.clone());
        }
        for info in &self.typed.types {
            match &info.kind {
                TypeKind::Record(r) => all.extend(r.fields.iter().map(|f| f.ty.clone())),
                TypeKind::Enum(e) => {
                    for v in &e.variants {
                        all.extend(v.fields.iter().map(|f| f.ty.clone()));
                    }
                }
                TypeKind::Contract(c) => all.extend(c.consts.iter().map(|k| k.ty.clone())),
                _ => {}
            }
        }
        loop {
            let before = found.len();
            for t in &all {
                self.mark_error_params(t, &mut found);
            }
            if found.len() == before {
                break;
            }
        }
        self.typed.error_params = found;
        self.errors_ready = true;
        for (id, args, spans, in_types) in std::mem::take(&mut self.pending_error_args) {
            self.in_types = in_types;
            self.check_error_args(id, &args, &spans);
        }
        self.in_types = false;
    }

    fn mark_error_params(&self, t: &Type, found: &mut HashSet<TypeParamId>) {
        match t {
            Type::Optional(x) | Type::List(x) => self.mark_error_params(x, found),
            Type::Tuple(xs) => xs.iter().for_each(|x| self.mark_error_params(x, found)),
            Type::Fn {
                params,
                ret,
                raises,
            } => {
                for r in raises {
                    if let Type::Param(q, _) = r {
                        found.insert(*q);
                    }
                    self.mark_error_params(r, found);
                }
                for x in params.iter().chain([&**ret]) {
                    self.mark_error_params(x, found);
                }
            }
            Type::Named(id, _, args) => {
                let params = &self.typed.types[id.0 as usize].params;
                for (p, a) in params.iter().zip(args) {
                    if let Type::Param(q, _) = a {
                        if found.contains(&p.id) {
                            found.insert(*q);
                        }
                    }
                    self.mark_error_params(a, found);
                }
            }
            _ => {}
        }
    }

    /// The type arguments of a use of type `id`: those at error positions
    /// must be error types, `None` or error parameters.
    pub(super) fn error_args(&mut self, id: DefId, args: &[Type], spans: &[Span]) {
        if self.errors_ready {
            self.check_error_args(id, args, spans);
        } else {
            self.pending_error_args
                .push((id, args.to_vec(), spans.to_vec(), self.in_types));
        }
    }

    fn check_error_args(&mut self, id: DefId, args: &[Type], spans: &[Span]) {
        let info = &self.typed.types[id.0 as usize];
        let owner = info.name.clone();
        let positions: Vec<(String, bool)> = info
            .params
            .iter()
            .map(|p| (p.name.clone(), self.typed.error_params.contains(&p.id)))
            .collect();
        for (k, (a, sp)) in args.iter().zip(spans).enumerate() {
            let Some((pname, true)) = positions.get(k) else {
                continue;
            };
            if self.error_args_seen.insert(*sp) {
                self.check_error_arg(&owner, pname, a, *sp);
            }
        }
    }

    /// One argument at an error position (`owner` is the type or function
    /// whose parameter `param` it is).
    fn check_error_arg(&mut self, owner: &str, param: &str, a: &Type, span: Span) {
        match a {
            Type::None | Type::Error => {}
            _ => match self.error_type_of(a) {
                Ok(t) => {
                    if !t.is_closed() && self.func.is_none() && self.in_types {
                        self.err(
                            Diagnostic::error(span, format!("`{t}` can't be used as an error type here"))
                                .with_note("an error type with type parameters can be named only in the signature or body of a function"),
                        );
                    } else {
                        self.note_error(&t);
                    }
                }
                Err(why @ NotError::Param) => self.not_an_error(span, a, why),
                Err(_) => self.err(
                    Diagnostic::error(span, format!("`{a}` can't be raised"))
                        .with_primary_label(format!("`{param}` is `{a}` here"))
                        .with_note(format!(
                            "`{owner}` raises its type parameter `{param}`, so `{param}` must be a `record` or `enum` you declare, or `None` to raise nothing"
                        )),
                ),
            },
        }
    }

    /// The inferred type arguments of a generic function call that stand
    /// for error types.
    pub(super) fn inferred_error_args(
        &mut self,
        fname: &str,
        sig: &FuncSig,
        targs: &[Type],
        call: &Expr,
        args: &[Arg],
    ) {
        for (p, a) in sig.tparams.iter().zip(targs) {
            if !self.typed.error_params.contains(&p.id) {
                continue;
            }
            let at = |ty: &Type| matches!(ty, Type::Param(q, _) if *q == p.id);
            let span = sig
                .params
                .iter()
                .enumerate()
                .find(|(_, s)| at(&s.ty))
                .and_then(|(j, s)| {
                    args.iter()
                        .find(|x| x.name.as_ref().is_some_and(|n| n.name == s.name))
                        .or_else(|| args.get(j).filter(|x| x.name.is_none()))
                })
                .map_or(call.span, |x| x.value.span);
            if self.error_args_seen.insert(span) {
                self.check_error_arg(fname, &p.name, a, span);
            }
        }
    }

    // ----- open generic error types ---------------------------------------

    /// Register an error type that appears in the current function: a
    /// closed one gets a variant of the program's error enum; one that
    /// mentions type parameters (`RuleFailed[E]`) is remembered for the
    /// function's bounds and for [`Checker::finish_errors`].
    pub(super) fn note_error(&mut self, t: &Type) {
        if t.is_closed() {
            self.error_set.insert(t.clone());
        } else if matches!(t, Type::Named(..)) && self.func.is_some() {
            if let Some(g) = self.cur_fn {
                let e = self.fn_errs.entry(g).or_default();
                if !e.open.contains(t) {
                    e.open.push(t.clone());
                }
            }
        }
    }

    /// The error types a function's signature mentions: its `raises` clause
    /// and the error arguments of its parameter and return types.
    pub(super) fn note_sig_errors(&mut self, sig: &FuncSig) {
        for t in &sig.raises {
            self.note_error(t);
        }
        let mut found = Vec::new();
        for t in sig.params.iter().map(|p| &p.ty).chain([&sig.ret]) {
            self.error_args_in(t, &mut found);
        }
        for t in found {
            self.note_error(&t);
        }
    }

    fn error_args_in(&self, t: &Type, out: &mut Vec<Type>) {
        match t {
            Type::Optional(x) | Type::List(x) => self.error_args_in(x, out),
            Type::Tuple(xs) => xs.iter().for_each(|x| self.error_args_in(x, out)),
            Type::Fn {
                params,
                ret,
                raises,
            } => {
                for r in raises {
                    if matches!(r, Type::Named(..)) && self.error_type_of(r).is_ok() {
                        out.push(r.clone());
                    }
                    self.error_args_in(r, out);
                }
                for x in params.iter().chain([&**ret]) {
                    self.error_args_in(x, out);
                }
            }
            Type::Named(id, _, args) => {
                let params = &self.typed.types[id.0 as usize].params;
                for (p, a) in params.iter().zip(args) {
                    if self.typed.error_params.contains(&p.id)
                        && matches!(a, Type::Named(..))
                        && self.error_type_of(a).is_ok()
                    {
                        out.push(a.clone());
                    }
                    self.error_args_in(a, out);
                }
            }
            _ => {}
        }
    }

    /// After every body is checked: which open error types each function
    /// needs `__Error` for (its own, plus its callees' as it instantiates
    /// them), and which closed instantiations of them the program reaches.
    pub(super) fn finish_errors(&mut self) {
        let fn_errs = std::mem::take(&mut self.fn_errs);
        let mut bounds: HashMap<FuncId, Vec<Type>> =
            fn_errs.iter().map(|(f, e)| (*f, e.open.clone())).collect();
        loop {
            let mut add: Vec<(FuncId, Type)> = Vec::new();
            for (g, e) in &fn_errs {
                for (h, map) in &e.calls {
                    for t in bounds.get(h).into_iter().flatten() {
                        let s = t.subst(map);
                        if !s.is_closed()
                            && s.depth() <= MAX_ERROR_DEPTH
                            && !bounds[g].contains(&s)
                            && !add.contains(&(*g, s.clone()))
                        {
                            add.push((*g, s));
                        }
                    }
                }
            }
            if add.is_empty() {
                break;
            }
            for (g, t) in add {
                bounds.entry(g).or_default().push(t);
            }
        }
        // Closed instantiations: start from every function as written, and
        // follow each call whose type arguments become closed.
        type Inst = Vec<(TypeParamId, Type)>;
        let mut seen: HashSet<(FuncId, String)> = HashSet::new();
        let mut work: Vec<(FuncId, Inst)> = fn_errs.keys().map(|f| (*f, Vec::new())).collect();
        // A contract's default hooks are instantiated by each implementation.
        for i in 0..self.typed.types.len() {
            let id = DefId(i as u32);
            let Some(imp) = self.typed.imp(id) else {
                continue;
            };
            let Some(cid) = imp.contract else { continue };
            let Some(cinfo) = self.typed.contract(cid) else {
                continue;
            };
            let map: Inst = self.typed.types[cid.0 as usize]
                .params
                .iter()
                .zip(&imp.args)
                .map(|(p, a)| (p.id, a.clone()))
                .collect();
            if map.iter().all(|(_, t)| t.is_closed()) {
                for h in cinfo.hooks.iter().filter(|h| !h.required) {
                    work.push((h.func, map.clone()));
                }
            }
        }
        while let Some((g, sigma)) = work.pop() {
            if !seen.insert((g, format!("{sigma:?}"))) {
                continue;
            }
            let Some(e) = fn_errs.get(&g) else { continue };
            for t in &e.open {
                let s = t.subst(&sigma);
                if s.is_closed() {
                    self.error_set.insert(s);
                }
            }
            for (h, m) in &e.calls {
                let m2: Inst = m.iter().map(|(p, t)| (*p, t.subst(&sigma))).collect();
                if m2
                    .iter()
                    .all(|(_, t)| t.is_closed() && t.depth() <= MAX_ERROR_DEPTH)
                {
                    work.push((*h, m2));
                }
            }
        }
        self.typed.error_bounds = bounds.into_iter().filter(|(_, v)| !v.is_empty()).collect();
    }

    // ----- where errors go ------------------------------------------------

    /// Record that a call can raise.
    pub(super) fn note_call_raises(&mut self, call: &Expr, func: &Expr) {
        let callee = match self.typed.res.uses.get(&func.span) {
            Some(Res::Func(f)) => Some(*f),
            _ => match self.typed.calls.get(&call.span) {
                Some(CallKind::Method { func, .. }) => Some(*func),
                Some(CallKind::ImplHook(f)) => Some(*f),
                Some(CallKind::Hook) => match &func.kind {
                    ExprKind::Field { name, .. } => match self.typed.member_refs.get(&name.span) {
                        Some(MemberRef::Func(f)) => Some(*f),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            },
        };
        let Some(f) = callee else { return };
        let Some(Some(sig)) = self.typed.sigs.get(f.0 as usize) else {
            // The callee's header has a syntax error: it may raise.
            if let Some(fc) = self.func.as_mut() {
                fc.unsure = true;
            }
            return;
        };
        // The callee's declared set, as this call instantiates it.
        let map: Vec<(TypeParamId, Type)> = if let Some(m) = self.hook_maps.get(&call.span) {
            m.clone()
        } else if let Some(targs) = self.typed.instances.get(&call.span) {
            sig.tparams
                .iter()
                .zip(targs)
                .map(|(p, t)| (p.id, t.clone()))
                .collect()
        } else {
            Vec::new()
        };
        if !map.is_empty() && self.func.is_some() {
            if let Some(g) = self.cur_fn {
                self.fn_errs
                    .entry(g)
                    .or_default()
                    .calls
                    .push((f, map.clone()));
            }
        }
        if sig.raises.is_empty() {
            return;
        }
        // An argument that isn't an error type was reported where it was
        // checked; it doesn't add an error here.
        let raises: Vec<Type> = subst_raises(&sig.raises, &map)
            .into_iter()
            .filter(|t| self.error_type_of(t).is_ok())
            .collect();
        self.call_raises(call, func, raises, true);
    }

    /// Register what a call raises: nothing becomes a silent call when
    /// `always` (the callee returns a `Result` regardless), else the call is
    /// recorded as raising and its errors go outward.
    pub(super) fn call_raises(
        &mut self,
        call: &Expr,
        func: &Expr,
        raises: Vec<Type>,
        always: bool,
    ) {
        let raises: Vec<Type> = raises.into_iter().filter(|t| !t.is_error()).collect();
        if raises.is_empty() {
            if always {
                self.typed.silent_calls.insert(call.span);
            }
            return;
        }
        for t in &raises {
            self.note_error(t);
        }
        self.typed.raising_calls.insert(call.span, raises.clone());
        let name_span = match &func.kind {
            ExprKind::Field { name, .. } => name.span,
            _ => func.span,
        };
        self.typed.raising_callees.insert(name_span, raises.clone());
        let text = self.snippet(func.span).to_string();
        let items = raises
            .into_iter()
            .map(|ty| Raised {
                ty,
                site: call.span,
                callee: Some(text.clone()),
                partial: None,
            })
            .collect();
        self.raise_out(items);
    }

    /// Send errors outward: to the enclosing `try` body or one-line
    /// `except`, or out of the function.
    pub(super) fn raise_out(&mut self, items: Vec<Raised>) {
        if items.is_empty() {
            return;
        }
        if self.func.is_none() && self.frames.is_empty() {
            let mut seen = HashSet::new();
            for it in &items {
                if !seen.insert(it.site) {
                    continue;
                }
                let tys: Vec<Type> = items
                    .iter()
                    .filter(|o| o.site == it.site)
                    .map(|o| o.ty.clone())
                    .collect();
                let callee = it.callee.clone().unwrap_or_default();
                let list = self.ticks(&tys, "and");
                self.err(
                    Diagnostic::error(
                        it.site,
                        format!("a top-level value can't call `{callee}`, which can raise {list}"),
                    )
                    .with_note(format!("compute it in a function that declares `raises {}`, or handle the error there", self.bar(&tys))),
                );
            }
            return;
        }
        if let Some(frame) = self.frames.last_mut() {
            for it in items {
                if !frame.iter().any(|o| o.site == it.site && o.ty == it.ty) {
                    frame.push(it);
                }
            }
            return;
        }
        self.boundary(items);
    }

    /// Errors reaching the end of the function must be declared.
    fn boundary(&mut self, items: Vec<Raised>) {
        let (declared, is_main, name, name_span) = {
            let f = self.func.as_ref().expect("in a function");
            (f.raises.clone(), f.is_main, f.name.clone(), f.name_span)
        };
        let mut sites: Vec<Span> = Vec::new();
        for it in &items {
            if !sites.contains(&it.site) {
                sites.push(it.site);
            }
        }
        for site in sites {
            let group: Vec<&Raised> = items.iter().filter(|i| i.site == site).collect();
            let mut undeclared: Vec<Type> = Vec::new();
            for it in &group {
                if declared.contains(&it.ty) {
                    self.func.as_mut().unwrap().used.insert(it.ty.clone());
                } else if !undeclared.contains(&it.ty) {
                    undeclared.push(it.ty.clone());
                }
            }
            if undeclared.is_empty() {
                continue;
            }
            let list = self.ticks(&undeclared, "and");
            let callee = group[0].callee.clone();
            let add = if declared.is_empty() {
                format!(
                    "add `raises {}` to `{name}`, or handle it with `try`/`except`",
                    self.bar(&undeclared)
                )
            } else {
                format!(
                    "add {} to the `raises` of `{name}`, or handle it with `try`/`except`",
                    list
                )
            };
            let mut d = match (&callee, is_main) {
                (Some(c), false) => Diagnostic::error(
                    site,
                    format!("`{c}` can raise {list}, which `{name}` doesn't declare"),
                )
                .with_primary_label(format!("this call can raise {list}"))
                .with_label(name_span, format!("`{name}` is declared here"))
                .with_note(add),
                (Some(c), true) => Diagnostic::error(
                    site,
                    format!("`{c}` can raise {list}, which `main` can't pass on"),
                )
                .with_primary_label(format!("this call can raise {list}"))
                .with_note(format!(
                    "handle it here with `try`/`except`, or `x = {c}(...) except e: ...`"
                )),
                (None, false) => Diagnostic::error(
                    site,
                    format!(
                        "`{name}` doesn't declare `raises {}`",
                        self.bar(&undeclared)
                    ),
                )
                .with_primary_label(format!("this raises {list}"))
                .with_note(add),
                (None, true) => Diagnostic::error(site, "`main` can't raise")
                    .with_primary_label(format!("this raises {list}"))
                    .with_note(
                        "handle the problem here instead, for example print it and `return`",
                    ),
            };
            let mut seen: Vec<&String> = Vec::new();
            for it in &group {
                if let Some(p) = &it.partial {
                    if !seen.contains(&p) {
                        seen.push(p);
                        d = d.with_note(p.clone());
                    }
                }
            }
            self.err(d);
        }
    }

    /// C9: a declared error type nothing in the body raises.
    pub(super) fn unused_raises(&mut self, body: Span) {
        let Some(f) = &self.func else { return };
        if f.exempt || f.unsure {
            return;
        }
        // An unknown name in the body may be the call that would raise.
        let unknown = self
            .typed
            .res
            .unknown
            .iter()
            .any(|u| u.file == body.file && body.start <= u.start && u.end <= body.end);
        if unknown {
            return;
        }
        let mut out = Vec::new();
        for (i, t) in f.raises.iter().enumerate() {
            if !f.used.contains(t) {
                if let Some(&sp) = f.raises_spans.get(i) {
                    out.push((t.clone(), sp, f.name.clone()));
                }
            }
        }
        for (t, sp, name) in out {
            let n = self.tname(&t);
            self.err(
                Diagnostic::error(
                    sp,
                    format!("`{name}` declares `raises {n}`, but nothing in it raises `{n}`"),
                )
                .with_primary_label("remove it from `raises`"),
            );
        }
    }

    // ----- raise ----------------------------------------------------------

    pub(super) fn raise_stmt(&mut self, stmt: &Stmt, value: Option<&Expr>) {
        match value {
            Some(e) => {
                let t = self.synth(e);
                if t.is_error() {
                    return;
                }
                match self.error_type_of(&t) {
                    Ok(id) => {
                        self.note_error(&id);
                        self.typed.raises_at.insert(stmt.span, id.clone());
                        self.raise_out(vec![Raised {
                            ty: id,
                            site: stmt.span,
                            callee: None,
                            partial: None,
                        }]);
                    }
                    Err(why) => self.not_an_error(e.span, &t, why),
                }
            }
            None => match self.handlers.last() {
                Some(Some(types)) => {
                    let items = types
                        .iter()
                        .map(|ty| Raised {
                            ty: ty.clone(),
                            site: stmt.span,
                            callee: None,
                            partial: None,
                        })
                        .collect();
                    self.raise_out(items);
                }
                _ => {
                    self.err(
                        Diagnostic::error(
                            stmt.span,
                            "a bare `raise` only works inside an `except` block",
                        )
                        .with_note("it raises the error being handled again; elsewhere, write `raise <error>`"),
                    );
                }
            },
        }
    }

    // ----- try / except ---------------------------------------------------

    fn line_of(&self, span: Span) -> usize {
        let src = (self.srcs)(span.file);
        1 + src[..span.start.min(src.len())].matches('\n').count()
    }

    pub(super) fn try_stmt(&mut self, stmt: &Stmt, body: &Block, arms: &[ExceptArm]) {
        let before = self.diags.len();
        self.frames.push(Vec::new());
        self.block(body);
        let raised = self.frames.pop().unwrap_or_default();
        let mut rtypes: Vec<Type> = Vec::new();
        for r in &raised {
            if !rtypes.contains(&r.ty) {
                rtypes.push(r.ty.clone());
            }
        }
        if rtypes.is_empty() {
            // An unknown name in the body may be the call that would raise.
            let unknown = self.typed.res.unknown.iter().any(|u| {
                u.file == body.span.file && body.span.start <= u.start && u.end <= body.span.end
            });
            if !self.damaged && !unknown && self.diags.len() == before {
                self.err(
                    Diagnostic::error(
                        Span::new(stmt.span.file, stmt.span.start, stmt.span.start + 3),
                        "nothing in this `try` can raise",
                    )
                    .with_primary_label("no call or `raise` in this block can fail")
                    .with_note("remove the `try`"),
                );
            }
            for arm in arms {
                if let Some(g) = &arm.guard {
                    self.condition(g);
                }
                self.block(&arm.body);
            }
            return;
        }
        let types = self.typed.types.clone();
        let env = exhaust::Env { types: &types };
        let mut rows: HashMap<Type, Vec<Vec<P>>> = HashMap::new();
        let mut arm_alts: Vec<Vec<(Type, TPat)>> = Vec::new();
        let mut any_error = self.damaged;
        for arm in arms {
            let errors_before = self.diags.len();
            self.pat_broken = false;
            let uncovered: Vec<Type> = rtypes
                .iter()
                .filter(|t| {
                    let r = rows.get(*t).cloned().unwrap_or_default();
                    exhaust::missing(&env, &r, &[(*t).clone()]).is_some()
                })
                .cloned()
                .collect();
            let alts = match &arm.pattern {
                None => rtypes
                    .iter()
                    .map(|t| (t.clone(), TPat::wild(t.clone())))
                    .collect(),
                Some(p) => self.except_pattern(p, &rtypes, &uncovered),
            };
            let arm_error = self.diags.len() > errors_before || self.pat_broken;
            any_error |= arm_error;
            let mut kept: Vec<(Type, TPat)> = Vec::new();
            for (t, tp) in &alts {
                let r = rows.get(t).cloned().unwrap_or_default();
                if exhaust::useful(&env, &r, &[tp.skeleton()], std::slice::from_ref(t)) {
                    kept.push((t.clone(), tp.clone()));
                }
            }
            if kept.is_empty() && !arm_error && !self.damaged {
                let end = arm
                    .pattern
                    .as_ref()
                    .map_or(arm.span.start + "except".len(), |p| p.span.end);
                let span = Span::new(arm.span.file, arm.span.start, end);
                self.err(
                    Diagnostic::error(span, "this `except` can never run")
                        .with_primary_label(
                            "every error it would catch is handled by the clauses above",
                        )
                        .with_note(
                            "remove it, or move it above the clause that handles those errors",
                        ),
                );
            }
            let mut applic: Vec<Type> = Vec::new();
            for (t, _) in &kept {
                if !applic.contains(t) {
                    applic.push(t.clone());
                }
            }
            self.handlers.push(Some(applic));
            let mark = self.narrow.len();
            if let Some(g) = &arm.guard {
                self.condition(g);
                let (when_true, _) = self.facts(g);
                self.narrow.extend(when_true);
            }
            self.block(&arm.body);
            self.narrow.truncate(mark);
            self.handlers.pop();
            if arm.guard.is_none() {
                for (t, tp) in &kept {
                    rows.entry(t.clone()).or_default().push(vec![tp.skeleton()]);
                }
            }
            arm_alts.push(kept);
        }
        // What passes up.
        let mut covered: Vec<Type> = Vec::new();
        let mut residual: Vec<Raised> = Vec::new();
        let line = self.line_of(stmt.span);
        for t in &rtypes {
            let ty = t.clone();
            let r = rows.get(t).cloned().unwrap_or_default();
            match exhaust::missing(&env, &r, std::slice::from_ref(&ty)) {
                None => covered.push(t.clone()),
                Some(_) if any_error => covered.push(t.clone()),
                Some(ex) => {
                    let partial = (!r.is_empty()).then(|| {
                        let shown = exhaust::show(&env, &ex[0], &ty);
                        format!(
                            "the `except` clauses at line {line} handle only some `{}` values: `{shown}` isn't handled",
                            self.tname(t)
                        )
                    });
                    for it in raised.iter().filter(|i| i.ty == *t) {
                        let mut it = it.clone();
                        it.partial = partial.clone().or(it.partial);
                        residual.push(it);
                    }
                }
            }
        }
        self.typed.tries.insert(
            stmt.span,
            TryInfo {
                types: rtypes,
                arms: arm_alts,
                covered,
            },
        );
        self.raise_out(residual);
    }

    fn all_wild(&self, rtypes: &[Type]) -> Vec<(Type, TPat)> {
        rtypes
            .iter()
            .map(|t| (t.clone(), TPat::wild(t.clone())))
            .collect()
    }

    fn named_type_ref(&self, t: DefId) -> Type {
        Type::Named(t, self.decl_name(t).as_str().into(), Vec::new())
    }

    fn one_type_error(&mut self, span: Span, name: &str, ts: &[Type]) {
        let list = self.ticks(ts, "or");
        let first = self.tname(&ts[0]);
        self.err(
            Diagnostic::error(
                span,
                format!("`{name}` would be {list}; a name can hold only one type"),
            )
            .with_note(format!(
                "write one clause per type: `except {first} as {name}:`"
            )),
        );
    }

    /// Resolve an `except` pattern against the error types `rtypes` that can
    /// reach it: the alternatives it can catch, per type.
    fn except_pattern(
        &mut self,
        p: &Pattern,
        rtypes: &[Type],
        uncovered: &[Type],
    ) -> Vec<(Type, TPat)> {
        match &p.kind {
            PatternKind::Error => {
                self.pat_broken = true;
                self.all_wild(rtypes)
            }
            PatternKind::Wildcard => self.all_wild(rtypes),
            PatternKind::Paren(inner) => self.except_pattern(inner, rtypes, uncovered),
            PatternKind::Binding(ident) => {
                let Some(&id) = self.typed.res.bindings.get(&ident.span) else {
                    return self.all_wild(rtypes);
                };
                match uncovered {
                    [t] => {
                        let ty = t.clone();
                        self.typed.local_types[id.0 as usize] = ty.clone();
                        vec![(
                            t.clone(),
                            TPat {
                                kind: TPatKind::Bind(id),
                                ty,
                            },
                        )]
                    }
                    [] => self.all_wild(rtypes),
                    many => {
                        self.one_type_error(p.span, &ident.name, many);
                        self.all_wild(rtypes)
                    }
                }
            }
            PatternKind::As { pat, name } => {
                let inner = self.except_pattern(pat, rtypes, uncovered);
                let Some(&id) = self.typed.res.bindings.get(&name.span) else {
                    return inner;
                };
                let mut tys: Vec<Type> = Vec::new();
                for (t, _) in &inner {
                    if !tys.contains(t) {
                        tys.push(t.clone());
                    }
                }
                if tys.len() > 1 {
                    let bare = match &pat.kind {
                        PatternKind::Ctor {
                            name: head,
                            targs: None,
                            ..
                        } => Some(head),
                        _ => None,
                    };
                    match bare {
                        Some(head) if tys.iter().all(|t| t.def_id() == tys[0].def_id()) => {
                            self.ambiguous_instances(head.span, &head.name, &tys);
                        }
                        _ => self.one_type_error(name.span, &name.name, &tys),
                    }
                    return inner;
                }
                if let Some(t) = tys.first() {
                    self.typed.local_types[id.0 as usize] = t.clone();
                }
                inner
                    .into_iter()
                    .map(|(t, tp)| {
                        let ty = tp.ty.clone();
                        (
                            t,
                            TPat {
                                kind: TPatKind::As(Box::new(tp), id),
                                ty,
                            },
                        )
                    })
                    .collect()
            }
            PatternKind::Or(alts) => {
                let mut out = Vec::new();
                let mut firsts = Vec::new();
                for a in alts {
                    let r = self.except_pattern(a, rtypes, uncovered);
                    if let Some((_, tp)) = r.first() {
                        firsts.push(tp.clone());
                    }
                    out.extend(r);
                }
                if firsts.len() == alts.len() {
                    self.check_or_bindings(alts, &firsts);
                }
                out
            }
            PatternKind::Ctor { name, targs, args } => {
                self.except_ctor(p, name, targs.as_deref(), args.as_deref(), rtypes)
            }
            PatternKind::Tuple(_) => {
                self.bad_except_pattern(p, true);
                Vec::new()
            }
            PatternKind::Literal(_) | PatternKind::None | PatternKind::List { .. } => {
                self.bad_except_pattern(p, false);
                Vec::new()
            }
        }
    }

    /// M4: a bare generic name when several instantiations reach.
    fn ambiguous_instances(&mut self, span: Span, name: &str, tys: &[Type]) {
        let list = self.ticks(tys, "and");
        let first = self.tname(&tys[0]);
        self.err(
            Diagnostic::error(span, format!("`{name}` is raised here as {list}"))
                .with_note(format!("say which one: `except {first} as p:`")),
        );
    }

    fn bad_except_pattern(&mut self, p: &Pattern, tuple: bool) {
        let mut d = Diagnostic::error(
            p.span,
            "an `except` pattern must match an error: a type, one of its cases, or `_`",
        );
        if tuple {
            d = d.with_note("to catch several types, write `except A | B:`");
        }
        self.err(d);
    }

    fn except_ctor(
        &mut self,
        p: &Pattern,
        name: &Ident,
        targs: Option<&[TypeExpr]>,
        args: Option<&[PatArg]>,
        rtypes: &[Type],
    ) -> Vec<(Type, TPat)> {
        let n = &name.name;
        if targs.is_none() && args.is_none() {
            let param = self
                .tparams
                .iter()
                .rev()
                .find(|(pn, _)| pn == n)
                .map(|(_, t)| t.clone());
            if let Some(pt) = param {
                if rtypes.contains(&pt) {
                    return vec![(pt.clone(), TPat::wild(pt))];
                }
                let list = self.ticks(rtypes, "and");
                self.err(
                    Diagnostic::error(name.span, format!("`{n}` is never raised in this `try`"))
                        .with_note(format!("this `try` can raise {list}")),
                );
                return Vec::new();
            }
        }
        let tid = self.typed.res.type_named(p.span.file, n);
        let mut shown = n.clone();
        if let Some(t) = tid {
            let cands: Vec<Type> = rtypes
                .iter()
                .filter(|r| r.def_id() == Some(t))
                .cloned()
                .collect();
            let mut chosen = cands.clone();
            if let Some(ts) = targs {
                let lowered: Vec<Type> = ts.iter().map(|te| self.lower(te, false)).collect();
                self.typed.type_refs.insert(name.span, t);
                if lowered.iter().any(Type::is_error) {
                    return Vec::new();
                }
                let want = Type::Named(t, n.as_str().into(), lowered);
                shown = want.to_string();
                chosen = cands.iter().filter(|c| **c == want).cloned().collect();
            } else if cands.len() > 1 && args.is_some() {
                self.typed.type_refs.insert(name.span, t);
                self.ambiguous_instances(name.span, n, &cands);
                return Vec::new();
            }
            if !chosen.is_empty() {
                self.typed.type_refs.insert(name.span, t);
                return chosen
                    .into_iter()
                    .map(|ty| {
                        if args.is_none() && self.typed.enum_info(t).is_some() {
                            return (ty.clone(), TPat::wild(ty));
                        }
                        let tp = self.ctor_pattern(p, name, args, &ty);
                        (ty, tp)
                    })
                    .collect();
            }
        }
        let holders: Vec<Type> = rtypes
            .iter()
            .filter(|t| {
                t.def_id().is_some_and(|t| {
                    self.typed
                        .enum_info(t)
                        .is_some_and(|e| e.variants.iter().any(|v| v.name == *n))
                })
            })
            .cloned()
            .collect();
        match holders.as_slice() {
            [h] => {
                let tp = self.ctor_pattern(p, name, args, h);
                vec![(h.clone(), tp)]
            }
            [] => {
                let list = self.ticks(rtypes, "and");
                let is_error_type = tid.is_some_and(|t| {
                    self.error_type_of(&self.named_type_ref(t)).is_ok()
                        || !self.typed.types[t.0 as usize].params.is_empty()
                });
                if let (Some(t), true) = (tid, is_error_type) {
                    self.typed.type_refs.insert(name.span, t);
                    let mut d = Diagnostic::error(
                        name.span,
                        format!("`{shown}` is never raised in this `try`"),
                    )
                    .with_note(format!("this `try` can raise {list}"));
                    if let Some(e) = rtypes.iter().find(|r| matches!(r, Type::Param(..))) {
                        d = d.with_note(format!(
                            "`{e}` may be `{shown}` when this is called, but here it is only known as `{e}`; catch it with `except {e}:`"
                        ));
                    }
                    self.err(d);
                } else if tid.is_some() {
                    self.bad_except_pattern(p, false);
                } else {
                    self.err(
                        Diagnostic::error(
                            name.span,
                            format!("no error raised in this `try` has a case `{n}`"),
                        )
                        .with_note(format!("this `try` can raise {list}")),
                    );
                }
                Vec::new()
            }
            many => {
                let a = self.tname(&many[0]);
                let b = self.tname(&many[1]);
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!("`{n}` is a case of both `{a}` and `{b}`"),
                    )
                    .with_note(format!(
                        "catch the type and `match` inside: `except {a} as e:`"
                    )),
                );
                Vec::new()
            }
        }
    }
}
