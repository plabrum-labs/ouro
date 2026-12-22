use std::collections::HashSet;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::is_empty_list;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::flow;
use crate::pipeline::sema::infer::{Infer, Pending, PendingCtx};
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::resolve::{did_you_mean, FuncId};
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::tree::{v, Kind};

impl Checker<'_> {
    pub(crate) fn signatures(&mut self) {
        let module = self.tree;
        let n = self.typed.res.func_locs.len();
        self.typed.sigs = vec![None; n];
        // Hooks of implementations are checked against their contract's
        // hooks, so those signatures come first.
        let is_impl_hook = |c: &Checker, i: usize| {
            c.typed.res.func_locs[i]
                .owner
                .is_some_and(|o| c.typed.imp(o).is_some())
        };
        let order: Vec<usize> = (0..n)
            .filter(|&i| !is_impl_hook(self, i))
            .chain((0..n).filter(|&i| is_impl_hook(self, i)))
            .collect();
        for i in order {
            let f = FuncId(i as u32);
            let owner = self.typed.res.func_locs[i].owner;
            let decl = self.typed.res.func_parts(module, f);
            if let Some(o) = owner {
                if self.typed.contract(o).is_some() || self.typed.imp(o).is_some() {
                    let mark = self.tparams.len();
                    if self.typed.imp(o).is_some_and(|i| i.target.is_some()) {
                        let params = self.typed.types[o.0 as usize].params.clone();
                        self.push_tparams(&params);
                    }
                    let sig = self.hook_signature(i, o);
                    self.tparams.truncate(mark);
                    self.typed.sigs[i] = sig;
                    continue;
                }
            }
            if decl.kind() == Kind::Value {
                // No annotation: the type is inferred from the initializer.
                let sig = decl.ret().map(|t| FuncSig {
                    params: Vec::new(),
                    ret: self.lower(t, false),
                    tparams: Vec::new(),
                    ..FuncSig::no_raises()
                });
                self.typed.sigs[i] = sig;
                continue;
            }
            let quiet = decl.broken().is_some();
            let mut ok = decl.broken().is_none();
            let tparams = self.declare_tparams(decl, false);
            let tmark = self.tparams.len();
            self.push_owner_tparams(f);
            self.push_tparams(&tparams);
            let mut params: Vec<ParamSig> = Vec::new();
            for (j, p) in crate::pipeline::tree::params(decl)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let is_self = owner.is_some() && j == 0 && p.name() == "self";
                let ty = match (p.ty(), owner) {
                    (None, Some(r)) => self.self_type(r),
                    (Some(t), Some(r)) if is_self => {
                        let ty = self.self_type(r);
                        let record = &self.typed.types[r.0 as usize].name;
                        self.err(
                            Diagnostic::error(t.span(), "`self` is written without a type")
                                .with_note(format!(
                                    "in a method of `{record}`, `self` is always {}",
                                    article(&ty)
                                )),
                        );
                        ty
                    }
                    (Some(t), _) => self.lower_param(t, quiet),
                    (None, None) => Type::Error,
                };
                params.push(ParamSig {
                    name: p.name(),
                    span: Some(p.name_span()),
                    ty,
                });
            }
            if owner.is_some() && !quiet {
                let property = decl.kind() == Kind::Property;
                let name = decl.name().text();
                let has_self = params.first().is_some_and(|p| p.name == "self");
                if !has_self && property {
                    ok = false;
                    self.err(
                        Diagnostic::error(
                            decl.name().span(),
                            "a property's first parameter must be `self`",
                        )
                        .with_note(format!("write `property {name}(self) -> ...:`")),
                    );
                } else if property && params.len() > 1 {
                    ok = false;
                    let ps = crate::pipeline::tree::params(decl).unwrap_or_default();
                    let extra = ps[1].span().to(ps[ps.len() - 1].span());
                    self.err(
                        Diagnostic::error(extra, "a property takes only `self`")
                            .with_note(format!("a property is read like a field, as in `x.{name}`; use a method (`def`) to take arguments")),
                    );
                }
            }
            self.param_defaults(decl, &params, owner);
            for (p, sig) in crate::pipeline::tree::params(decl)
                .unwrap_or_default()
                .into_iter()
                .zip(&params)
            {
                if let Some(&id) = self.typed.res.bindings.get(&p.name_span()) {
                    self.typed.local_types[id.0 as usize] = sig.ty.clone();
                }
            }
            let ret = match decl.ret() {
                Some(t) => self.lower(t, quiet),
                None => Type::Error,
            };
            let (raises, raises_spans, raises_span) = self.def_raises(i, decl, quiet);
            self.tparams.truncate(tmark);
            self.typed.sigs[i] = ok.then_some(FuncSig {
                params,
                ret,
                lends: decl.lends().is_some() && self.lends_misplaced(f, decl).is_none(),
                tparams,
                raises,
                raises_spans,
                raises_span,
            });
        }
        // `main`, if present, must be `def main() -> None`.
        if let Some(id) = self.typed.res.main_func() {
            let decl = self.typed.res.func_parts(module, id);
            if let Some(sig) = &self.typed.sigs[id.0 as usize] {
                let has_params = !sig.params.is_empty();
                let bad_ret = !sig.ret.is_error() && sig.ret != Type::None;
                let problem = match (has_params, bad_ret) {
                    (true, true) => Some(format!(
                        "this `main` takes parameters and returns `{}`",
                        sig.ret
                    )),
                    (true, false) => Some("this `main` takes parameters".to_string()),
                    (false, true) => Some(format!("this `main` returns `{}`", sig.ret)),
                    (false, false) => None,
                };
                if let Some(problem) = problem {
                    let header =
                        head_span(decl).to(decl.ret().map_or(decl.name().span(), |t| t.span()));
                    self.err(
                        Diagnostic::error(header, "`main` must be declared as `def main() -> None`")
                            .with_primary_label(problem)
                            .with_note("`main` is where the program starts; it takes no arguments and returns nothing"),
                    );
                }
            }
        }
    }

    /// Record the defaults of `decl`'s parameters and report the ones that
    /// can't work: after a parameter without one, or in a type with a
    /// generic parameter, whose representation the caller doesn't know.
    fn param_defaults(&mut self, decl: v::DeclParts, params: &[ParamSig], owner: Option<DefId>) {
        let in_contract = owner.is_some_and(|o| self.typed.contract(o).is_some());
        let mut seen: Option<Span> = None;
        for (p, sig) in crate::pipeline::tree::params(decl)
            .unwrap_or_default()
            .into_iter()
            .zip(params)
        {
            let Some(default) = p.default() else {
                if let Some(first) = seen.filter(|_| p.ty().is_some()) {
                    self.err(
                        Diagnostic::error(
                            p.name_span(),
                            format!(
                                "parameter `{}` has no default but follows one that has",
                                p.name()
                            ),
                        )
                        .with_label(first, "this parameter has a default")
                        .with_note("put the parameters with defaults last"),
                    );
                }
                continue;
            };
            seen.get_or_insert(p.name_span());
            if decl.kind() == Kind::Property || in_contract {
                self.err(Diagnostic::error(
                    p.span(),
                    "a property or a contract hook can't have parameter defaults",
                ));
            } else if sig.ty.has_params() {
                self.err(
                    Diagnostic::error(
                        default.span(),
                        format!("`{}` has a default, but its type `{}` mentions a type parameter", p.name(), sig.ty),
                    )
                    .with_note("give the default to a parameter whose type is known, or pass it at each call"),
                );
            } else {
                self.typed
                    .param_defaults
                    .insert(p.name_span(), default.node().clone());
            }
        }
    }

    /// Check the defaults of `decl`'s parameters against their types. A
    /// default runs at the call, so it can't see the parameters or raise.
    fn check_param_defaults(&mut self, decl: v::DeclParts) {
        for (p, ty) in crate::pipeline::tree::params(decl)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| Some((p, p.ty()?)))
        {
            let Some(default) = p.default() else { continue };
            if !self.typed.param_defaults.contains_key(&p.name_span()) {
                continue;
            }
            let expected = self.lower(ty, true);
            self.check_detached(default, &expected, ty.span(), "a default");
        }
    }

    /// Check `e` against `expected` outside any function, where nothing can
    /// raise. `what` names it in messages.
    pub(crate) fn check_detached(
        &mut self,
        e: v::Expr,
        expected: &Type,
        ty_span: Span,
        what: &'static str,
    ) {
        let saved = (
            self.func.take(),
            std::mem::take(&mut self.narrow),
            std::mem::replace(&mut self.outside_fn, what),
        );
        self.check(e, expected, &Ctx::Annotation(ty_span));
        (self.func, self.narrow, self.outside_fn) = saved;
    }

    pub(crate) fn push_owner_tparams(&mut self, f: FuncId) {
        let Some(o) = self.typed.res.func_locs[f.0 as usize].owner else {
            return;
        };
        let params = self.typed.types[o.0 as usize].params.clone();
        if self.typed.any_record(o).is_some() || self.typed.enum_info(o).is_some() {
            self.push_tparams(&params);
        }
    }

    pub(crate) fn self_type(&mut self, r: crate::pipeline::sema::types::DefId) -> Type {
        let info = &self.typed.types[r.0 as usize];
        if let (Some(list), [p]) = (self.typed.res.known(Known::List), &info.params[..]) {
            if list == r {
                return Type::List(Box::new(Type::Param(p.id, p.name.as_str().into())));
            }
        }
        if let (Some(dict), [k, v]) = (self.typed.res.known(Known::Dict), &info.params[..]) {
            if dict == r {
                let param = |p: &TypeParamInfo| Type::Param(p.id, p.name.as_str().into());
                return Type::Dict(Box::new(param(k)), Box::new(param(v)));
            }
        }
        match &info.kind {
            TypeKind::Record(_) | TypeKind::Enum(_) if !info.params.is_empty() => Type::Named(
                r,
                info.name.as_str().into(),
                info.params
                    .iter()
                    .map(|p| Type::Param(p.id, p.name.as_str().into()))
                    .collect(),
            ),
            _ => self.named_type(r),
        }
    }

    pub(crate) fn decl(&mut self, id: FuncId, decl: v::DeclParts) {
        self.check_lends_placement(id, decl);
        let mark = self.tparams.len();
        self.push_owner_tparams(id);
        if let Some(Some(sig)) = self.typed.sigs.get(id.0 as usize) {
            let tps = sig.tparams.clone();
            self.push_tparams(&tps);
        }
        self.check_param_defaults(decl);
        self.check_extern(id, decl);
        self.note_stub(id, decl);
        self.decl_inner(id, decl);
        self.tparams.truncate(mark);
    }

    pub(crate) fn decl_inner(&mut self, id: FuncId, decl: v::DeclParts) {
        if decl.kind() == Kind::Value {
            self.value_decl(id, decl);
            return;
        }
        let Some(body) = decl.body() else { return };
        let ret = match &self.typed.sigs[id.0 as usize] {
            Some(sig) => sig.ret.clone(),
            None => match decl.ret() {
                Some(t) => self.lower(t, true),
                None => Type::Error,
            },
        };
        let sig = self.typed.sigs[id.0 as usize].clone();
        let owner = self.typed.res.func_locs[id.0 as usize].owner;
        let in_contract = owner.is_some_and(|o| self.typed.contract(o).is_some());
        self.cur_fn = Some(id);
        self.fn_errs.entry(id).or_default();
        if let Some(sig) = &sig {
            self.note_sig_errors(sig);
        }
        self.func = Some(FuncCtx {
            name: decl.name().text().to_string(),
            name_span: decl.name().span(),
            ret: ret.clone(),
            ret_span: decl.ret().as_ref().map(|t| t.span()),
            raises: sig.as_ref().map(|s| s.raises.clone()).unwrap_or_default(),
            raises_spans: sig
                .as_ref()
                .map(|s| s.raises_spans.clone())
                .unwrap_or_default(),
            used: HashSet::new(),
            is_main: self.typed.res.main_func() == Some(id),
            unsure: false,
            exempt: in_contract,
            lends: decl.lends().map(|_| sig.as_ref().is_some_and(|s| s.lends)),
        });
        self.frames.clear();
        self.handlers.clear();
        let diags_before = self.diags.len();
        self.narrow.clear();
        let span = decl.span();
        self.damaged = self
            .syntax_errors
            .iter()
            .any(|e| e.file == span.file && span.start <= e.start && e.start <= span.end);
        self.lend_cleanup.clear();
        if !self.damaged && sig.as_ref().is_some_and(|s| s.lends) {
            self.lending_paths(decl, body);
        }
        self.block(body);
        self.lend_cleanup.clear();
        if self.damaged {
            self.func = None;
            return;
        }
        if self.diags.len() == diags_before {
            self.unused_raises(body.span());
        }
        flow::unreachable(
            (self.srcs)(body.span().file),
            body,
            &self.unknown_stmts,
            &mut self.diags,
        );
        let lending = decl.lends().is_some();
        if !lending && !ret.is_error() && ret != Type::None {
            let ret_span = decl.ret().map_or(decl.name().span(), |t| t.span());
            let expansions = &self.typed.res.expansions;
            let missing = flow::missing_return(
                (self.srcs)(body.span().file),
                decl,
                body,
                &ret.to_string(),
                ret_span,
                &self.unknown_stmts,
                &|b| crate::constructs::macros::check::is_elif_else(b, expansions),
            );
            self.diags.extend(missing);
        }
        self.func = None;
    }

    pub(crate) fn synth_args(&mut self, args: &[v::Arg]) {
        for a in args {
            // The callee isn't known, so nothing is expected of the argument.
            self.synth_with(a.value(), Type::Error);
        }
    }

    /// Match `args` to `params` by Python's rules and check each one.
    pub(crate) fn args<'e>(
        &mut self,
        call: v::Expr,
        fname: &str,
        def: Option<Span>,
        params: &[ParamSig],
        args: &'e [v::Arg<'e>],
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        if self.core_call_habit(fname, def, args, infer) {
            return;
        }
        // A positional argument after a keyword one is a syntax error that
        // has been reported; don't guess how the arguments were meant.
        let mut seen_kw = false;
        for a in args {
            if a.name().is_some() {
                seen_kw = true;
            } else if seen_kw {
                self.synth_args(args);
                return;
            }
        }
        let with_def = |d: Diagnostic| match def {
            Some(span) => d.with_label(span, format!("`{fname}` is defined here")),
            None => d,
        };
        let mut filled: Vec<Option<Span>> = vec![None; params.len()];
        // An unknown or repeated keyword is usually a misspelled parameter,
        // so don't also report that parameter as missing.
        let mut suppress_missing = false;
        let positional: Vec<&v::Arg> = args.iter().filter(|a| a.name().is_none()).collect();
        for (i, a) in positional.iter().enumerate() {
            match params.get(i) {
                Some(p) => {
                    if i + 1 == params.len() && self.takes_names(fname, params) {
                        self.err(
                            Diagnostic::error(a.span(), "`names` is passed by keyword")
                                .with_note("write `names=...`"),
                        );
                        self.synth(a.value());
                    } else {
                        self.arg(a.value(), p, fname, infer);
                    }
                    filled[i] = Some(a.span());
                }
                None => {
                    if i == params.len() {
                        let n = params.len();
                        let d = Diagnostic::error(
                            a.span(),
                            format!(
                                "`{fname}` takes {n} argument{}, but {} were given",
                                if n == 1 { "" } else { "s" },
                                positional.len()
                            ),
                        )
                        .with_primary_label("unexpected argument");
                        self.err(with_def(d));
                    }
                    self.synth(a.value());
                }
            }
        }
        for a in args {
            let Some(kw) = a.name() else { continue };
            match params.iter().position(|p| p.name == kw.text()) {
                None => {
                    suppress_missing = true;
                    let mut d = Diagnostic::error(
                        kw.span(),
                        format!("`{fname}` has no parameter named `{}`", kw.text()),
                    );
                    if let Some(s) = did_you_mean(kw.text(), params.iter().map(|p| p.name.as_str()))
                    {
                        d = d.with_note(format!("did you mean `{s}`?"));
                    }
                    self.err(with_def(d));
                    self.synth(a.value());
                }
                Some(i) => {
                    if let Some(first) = filled[i] {
                        suppress_missing = true;
                        self.err(
                            Diagnostic::error(
                                kw.span(),
                                format!("argument `{}` is given twice", kw.text()),
                            )
                            .with_label(first, "first given here"),
                        );
                        self.synth(a.value());
                    } else {
                        let p = &params[i];
                        self.arg(a.value(), p, fname, infer);
                        filled[i] = Some(a.span());
                    }
                }
            }
        }
        let names_default = self.leaves_out_names(fname, params, &filled);
        if names_default {
            self.typed.default_names.insert(call.span());
        }
        let mut omitted = Vec::new();
        let missing: Vec<String> = params
            .iter()
            .zip(&filled)
            .filter(|(p, f)| {
                if f.is_some() || (names_default && p.name == "names") {
                    return false;
                }
                match p.span.filter(|s| self.typed.param_defaults.contains_key(s)) {
                    Some(key) => {
                        omitted.push((p.name.clone(), key));
                        false
                    }
                    None => true,
                }
            })
            .map(|(p, _)| format!("`{}`", p.name))
            .collect();
        if !omitted.is_empty() {
            self.typed.omitted.insert(call.span(), omitted);
        }
        if !missing.is_empty() && !suppress_missing {
            let list = match missing.as_slice() {
                [one] => format!("argument {one}"),
                [init @ .., last] => format!("arguments {} and {last}", init.join(", ")),
                [] => unreachable!(),
            };
            let sig = params
                .iter()
                .map(|p| format!("{}: {}", p.name, p.ty))
                .collect::<Vec<_>>()
                .join(", ");
            let d = Diagnostic::error(call.span(), format!("missing {list} in call to `{fname}`"))
                .with_note(format!("`{fname}` takes `({sig})`"));
            self.err(with_def(d));
        }
    }

    /// A call of `encode` or `decode` (`Json`'s hooks) that leaves out the
    /// last parameter, `names: Names`: it is `Names.AsWritten`.
    fn takes_names(&self, fname: &str, params: &[ParamSig]) -> bool {
        let Some(names) = self.typed.res.library_item("json", "Names") else {
            return false;
        };
        (fname.ends_with("encode") || fname.ends_with("decode"))
            && params.last().is_some_and(|p| {
                p.name == "names" && matches!(&p.ty, Type::Named(id, ..) if *id == names)
            })
    }

    fn leaves_out_names(&self, fname: &str, params: &[ParamSig], filled: &[Option<Span>]) -> bool {
        let last = params.len().wrapping_sub(1);
        self.takes_names(fname, params) && filled.get(last).is_some_and(Option::is_none)
    }

    /// Check one argument against a parameter. With an inference context,
    /// an argument for a parameter that mentions generic parameters is
    /// synthesized and unified now and compared with the instantiated
    /// parameter type in [`Checker::finish_infer`].
    pub(crate) fn arg<'e>(
        &mut self,
        value: v::Expr<'e>,
        p: &ParamSig,
        fname: &str,
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        if let Type::TypeOf(inner) = &p.ty {
            return self.type_arg(value, inner, fname, &p.name, infer);
        }
        match infer {
            Some(inf) if p.ty.has_params() => {
                // An empty list takes its type from the instantiated
                // parameter, so it can't be synthesized yet.
                let hint = inf.hint(&p.ty);
                let lambda = is_lambda(value);
                let found =
                    (!lambda && !self.needs_expected(value)).then(|| self.synth_with(value, hint));
                if let Some(found) = &found {
                    if found.is_optional()
                        && matches!(p.ty, Type::List(_))
                        && super::habits::is_habit_fn(fname)
                    {
                        self.might_be_none(value, found);
                        inf.saw_error = true;
                        return;
                    }
                    if !self.unify_arg(inf, &p.ty, found, value) {
                        return;
                    }
                }
                inf.pending.push(Pending {
                    expr: value,
                    found,
                    pat: p.ty.clone(),
                    ctx: PendingCtx::Arg {
                        func: fname.to_string(),
                        param: p.clone(),
                    },
                    lambda,
                });
            }
            _ => self.check(
                value,
                &p.ty,
                &Ctx::Arg {
                    func: fname,
                    param: p,
                },
            ),
        }
    }

    /// Whether `e` can't be given a type without knowing what is expected: an
    /// empty list, or a case of a generic enum without a payload
    /// (`Tree.Leaf`). Such an argument waits until the other arguments have
    /// determined the type parameters, whatever order they are written in.
    pub(crate) fn needs_expected(&self, e: v::Expr) -> bool {
        if is_empty_list(e) {
            return true;
        }
        let v::Expr::Attr(a) = strip_parens(e) else {
            return false;
        };
        match self.typed.res.uses.get(&strip_parens(a.base()).span()) {
            Some(Res::Type(id)) => {
                self.typed.enum_info(*id).is_some()
                    && !self.typed.types[id.0 as usize].params.is_empty()
            }
            _ => false,
        }
    }

    /// Unify one argument's type with its parameter type, reporting two
    /// arguments that need the same type parameter to be different types.
    pub(crate) fn unify_arg(
        &mut self,
        inf: &mut Infer,
        pat: &Type,
        found: &Type,
        value: v::Expr,
    ) -> bool {
        if let Err(c) = inf.unify(pat, found, value.span()) {
            let mut d = Diagnostic::error(
                value.span(),
                format!("expected `{}`, found `{}`", c.first, c.second),
            )
            .with_primary_label(format!(
                "this is `{}`, but `{}` is already `{}`",
                c.second, c.param, c.first
            ));
            if let Some(at) = c.first_at {
                d = d.with_label(
                    at,
                    format!("`{}` is `{}` because of this argument", c.param, c.first),
                );
            }
            d = d.with_note(format!(
                "`{}` and `{}` are different types, and `{}` must be one type for every argument that uses it",
                c.first, c.second, c.param
            ));
            self.err(d);
            return false;
        }
        true
    }

    /// Finish a generic call or construction: every parameter must be
    /// known, each argument must fit its instantiated parameter, and `Eq`
    /// bounds must hold. Returns the type arguments in declaration order,
    /// or `None` after an error.
    pub(crate) fn finish_infer(
        &mut self,
        mut inf: Infer,
        call: v::Expr,
        what: &str,
    ) -> Option<Vec<Type>> {
        // Lambdas wait for the other arguments to determine their parameter
        // types.
        for i in 0..inf.pending.len() {
            if !inf.pending[i].lambda {
                continue;
            }
            let expr = inf.pending[i].expr;
            let pat = inf.pending[i].pat.clone();
            let hint = if inf.saw_error {
                Type::Error
            } else {
                inf.hint(&pat)
            };
            let found = self.synth_with(expr, hint);
            self.unify_arg(&mut inf, &pat, &found, expr);
            inf.pending[i].found = Some(found);
        }
        // `T: Model[K]` determines `K` once `T` is known.
        for p in inf.params.clone() {
            let cs = self.typed.param_contracts.get(&p.id).cloned();
            for (c, cargs) in cs.into_iter().flatten() {
                let Some((_, t)) = inf.map().into_iter().find(|(id, _)| *id == p.id) else {
                    continue;
                };
                if let Some(have) = self.impl_args(&t, c) {
                    for (pat, found) in cargs.iter().zip(&have) {
                        let _ = inf.unify(pat, found, call.span());
                    }
                }
            }
        }
        let map = inf.map();
        let mut args = Vec::new();
        let mut missing = None;
        for p in &inf.params {
            match map.iter().find(|(id, _)| *id == p.id) {
                Some((_, t)) => args.push(t.clone()),
                None => {
                    missing.get_or_insert(p.name.clone());
                }
            }
        }
        let mut ok = true;
        if let Some(name) = missing {
            if inf.saw_error || !self.contract_bounds_hold(&inf, &map, call, what) {
                return None;
            }
            let mut d = Diagnostic::error(
                call.span(),
                format!("can't tell what type `{name}` is in this use of `{what}`"),
            )
            .with_primary_label(format!("nothing here determines `{name}`"));
            d = d.with_note(
                "add a type annotation to the name, or return it from a function that declares its type",
            );
            self.err(d);
            return None;
        }
        for pend in &inf.pending {
            let expected = pend.pat.subst(&map);
            let ctx = match &pend.ctx {
                PendingCtx::Arg { func, param } => Ctx::Arg { func, param },
                PendingCtx::Field { record, field } => Ctx::Field { record, field },
            };
            match &pend.found {
                Some(found) => self.expect(pend.expr, found, &expected, &ctx),
                None => self.check(pend.expr, &expected, &ctx),
            }
        }
        for p in &inf.params {
            if !p.eq {
                continue;
            }
            let Some((_, t)) = map.iter().find(|(id, _)| *id == p.id) else {
                continue;
            };
            if !self.typed.is_eq(t) {
                let at = inf
                    .bound
                    .iter()
                    .find(|b| b.id == p.id)
                    .and_then(|b| b.at)
                    .unwrap_or(call.span());
                let mut d = Diagnostic::error(
                    at,
                    format!("`{t}` can't be used for `{}`, which must be `Eq`", p.name),
                )
                .with_primary_label(format!(
                    "`{what}` needs `{}: Eq`, but this is `{t}`",
                    p.name
                ));
                match t.without_none() {
                    f if self.typed.is_float(f) => {
                        d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                    }
                    _ if contains_fn(t) => {
                        d = d.with_note(FN_EQ_NOTE);
                    }
                    Type::Named(r, rn, ..) if self.declared_eq(*r) => {
                        d = d.with_note(format!(
                            "`{rn}` is `Eq` only when its type arguments are, and one of the arguments of `{t}` isn't"
                        ));
                    }
                    Type::Named(r, rn, ..) if self.typed.record(*r).is_some() => {
                        d = d.with_note(format!(
                            "`{rn}` doesn't implement `Eq`; declare it as `record {rn} implements Eq:`"
                        ));
                    }
                    Type::Named(r, rn, ..) if self.typed.enum_info(*r).is_some() => {
                        d = d.with_note(format!(
                            "`{rn}` doesn't implement `Eq`; declare it as `enum {rn} implements Eq:`"
                        ));
                    }
                    _ => {}
                }
                self.err(d);
                ok = false;
            }
        }
        for p in inf.params.iter().filter(|p| p.ord) {
            let Some((_, t)) = map.iter().find(|(id, _)| *id == p.id) else {
                continue;
            };
            if !self.typed.is_ord(t) {
                let at = inf
                    .bound
                    .iter()
                    .find(|b| b.id == p.id)
                    .and_then(|b| b.at)
                    .unwrap_or(call.span());
                let note = self.ord_note(t);
                let msg = if what == "sorted_by" {
                    format!("`{what}` can't order keys of type `{t}`")
                } else {
                    format!("`{what}` can't order `{t}` values")
                };
                self.err(Diagnostic::error(at, msg).with_note(note));
                ok = false;
            }
        }
        ok &= self.contract_bounds_hold(&inf, &map, call, what);
        ok.then_some(args)
    }
}
