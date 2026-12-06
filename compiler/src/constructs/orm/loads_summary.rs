//! The load analysis across functions. Each function gets a [`FnSummary`]:
//! the relationships it reads from each parameter (including through the
//! functions it calls) and what it returns. Summaries are computed round by
//! round until they stop changing, which handles recursion; then one more
//! walk reports the errors.
//!
//! At every call of a user function, the arguments' loads are checked against
//! the callee's reads, and the call's value is the callee's return state. A
//! function value chosen at runtime (a parameter, a local, a field) is
//! assumed to read every relationship path its parameter type can reach; a
//! path stops before it revisits a model.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::constructs::orm::check::relation_id_note;
use crate::constructs::orm::load_state::*;
use crate::constructs::orm::loads::{Env, Walker};
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::{FuncId, Res};
use crate::pipeline::sema::typed::{CallKind, ListMethod, Typed};
use crate::pipeline::sema::types::{DefId, Type};

/// The most rounds before the summaries are taken as they are.
const MAX_ROUNDS: usize = 32;

/// Check every function of the program. Returns the errors and each
/// function's summary.
pub fn check_loads(
    module: &Module,
    typed: &Typed,
) -> (Vec<Diagnostic>, HashMap<FuncId, FnSummary>) {
    let mut summaries: HashMap<FuncId, FnSummary> = (0..typed.res.func_locs.len())
        .map(|i| {
            let empty = FnSummary {
                reads: Vec::new(),
                ret: State::Bottom,
            };
            (FuncId(i as u32), empty)
        })
        .collect();
    for _ in 0..MAX_ROUNDS {
        let (_, next) = round(module, typed, &summaries);
        if next == summaries {
            break;
        }
        summaries = next;
    }
    let (diags, _) = round(module, typed, &summaries);
    (diags, summaries)
}

/// Walk every function once with these summaries: the errors found and the
/// summaries the walk produced.
fn round(
    module: &Module,
    typed: &Typed,
    summaries: &HashMap<FuncId, FnSummary>,
) -> (Vec<Diagnostic>, HashMap<FuncId, FnSummary>) {
    let mut w = Walker {
        typed,
        module,
        summaries,
        env: Env::new(),
        diags: Vec::new(),
        reported: HashSet::new(),
        reads: Vec::new(),
        ret: State::Bottom,
        func_name: String::new(),
        param_names: Vec::new(),
    };
    let mut next = HashMap::new();
    for i in 0..typed.res.func_locs.len() {
        let f = FuncId(i as u32);
        let decl = typed.res.func_decl(module, f);
        if decl.header_error {
            continue;
        }
        w.function(decl);
        w.check_form_object(f, decl);
        next.insert(
            f,
            FnSummary {
                reads: std::mem::take(&mut w.reads),
                ret: std::mem::replace(&mut w.ret, State::Bottom),
            },
        );
    }
    (w.diags, next)
}

/// `f` or `dao.f`, as written.
fn callee_text(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Name(n) => n.clone(),
        ExprKind::Field { base, name } => match &base.kind {
            ExprKind::Name(b) => format!("{b}.{}", name.name),
            _ => name.name.clone(),
        },
        _ => "a function".to_string(),
    }
}

impl Walker<'_> {
    /// A detail or action's object is what its group's `load` returns:
    /// check what the form reads of it against that function's summary.
    fn check_form_object(&mut self, me: FuncId, decl: &Decl) {
        let Some(form) = &decl.form else { return };
        if !matches!(form.word.name.as_str(), "detail" | "action") {
            return;
        }
        let first_is_object = decl
            .params
            .iter()
            .flatten()
            .next()
            .is_some_and(|p| p.ty.is_none() && p.default.is_none());
        if !first_is_object {
            return;
        }
        let name = &form.path.parts[0].name;
        let module = self.typed.res.func_module(me);
        let group = (0..self.typed.res.func_locs.len())
            .map(|i| FuncId(i as u32))
            .find(|&g| {
                let d = self.typed.res.func_decl(self.module, g);
                crate::constructs::web::check::is_group(d)
                    && d.name.name == *name
                    && self.typed.res.func_module(g) == module
            });
        let Some(group) = group else { return };
        let gdecl = self.typed.res.func_decl(self.module, group);
        let Some(load) = gdecl
            .params
            .iter()
            .flatten()
            .find(|p| p.name.name == "load")
            .and_then(|p| p.default.as_ref())
        else {
            return;
        };
        let Some(Res::Func(f)) = self.typed.res.uses.get(&load.span) else {
            return;
        };
        let summaries = self.summaries;
        let Some(sum) = summaries.get(f) else { return };
        let state = self.apply_ret(&sum.ret, &[], load.span, &callee_text(load));
        for read in std::mem::take(&mut self.reads) {
            if read.param == 0 {
                self.check_read(read.span, &read, &state);
            }
            self.add_read(read);
        }
    }

    /// Record a read of a parameter, once per path.
    pub(super) fn add_read(&mut self, read: ParamRead) {
        if !self
            .reads
            .iter()
            .any(|r| r.param == read.param && r.path == read.path)
        {
            self.reads.push(read);
        }
    }

    /// A call that isn't a query, a session call or a list method: user
    /// functions are checked against their summary, function values against
    /// the runtime rule.
    pub(super) fn user_call(
        &mut self,
        e: &Expr,
        func: &Expr,
        receiver: Option<&Expr>,
        args: &[Arg],
        kind: Option<CallKind>,
    ) -> State {
        let direct = match &kind {
            Some(CallKind::Method { func: f, .. } | CallKind::ImplHook(f)) => Some(*f),
            None => match self.typed.res.uses.get(&func.span) {
                Some(Res::Func(f)) => Some(*f),
                _ => None,
            },
            _ => None,
        };
        let with_receiver = matches!(kind, Some(CallKind::Method { receiver: true, .. }));
        let mut states: Vec<State> = Vec::new();
        if let Some(r) = receiver {
            let s = self.expr(r);
            if with_receiver {
                states.push(s);
            }
        } else if !matches!(func.kind, ExprKind::Name(_)) || matches!(kind, Some(CallKind::FnValue))
        {
            self.expr(func);
        }
        let names: Vec<String> = match direct {
            Some(f) => self
                .typed
                .res
                .func_decl(self.module, f)
                .params
                .iter()
                .flatten()
                .map(|p| p.name.name.clone())
                .collect(),
            None => Vec::new(),
        };
        for a in args {
            let s = self.expr(&a.value);
            let at = match &a.name {
                Some(n) => names.iter().position(|p| *p == n.name),
                None => Some(states.len()),
            };
            if let Some(at) = at {
                if states.len() <= at {
                    states.resize(at + 1, State::Unknown);
                }
                states[at] = s;
            }
        }
        if let Some(f) = direct {
            return self.apply_direct(e.span, f, &states, &callee_text(func));
        }
        if matches!(kind, Some(CallKind::FnValue)) {
            if let Some(t) = self.typed.expr_types.get(&func.span).cloned() {
                self.apply_runtime(e.span, &t, &states);
            }
        }
        State::Unknown
    }

    /// An argument of a list method that may be a function: a named
    /// function is checked against its summary, any other function value
    /// against the runtime rule. Returns the state of what it returns.
    pub(super) fn function_arg(&mut self, m: ListMethod, e: &Expr, elems: &State) -> State {
        let params = match m {
            ListMethod::Fold => vec![State::Unknown, elems.clone()],
            _ => vec![elems.clone()],
        };
        let direct = match &e.kind {
            ExprKind::Name(_) | ExprKind::Field { .. } => match self.typed.res.uses.get(&e.span) {
                Some(Res::Func(f)) => Some(*f),
                _ => None,
            },
            _ => None,
        };
        if let Some(f) = direct {
            return self.apply_direct(e.span, f, &params, &callee_text(e));
        }
        self.expr(e);
        if let Some(t @ Type::Fn { .. }) = self.typed.expr_types.get(&e.span).cloned() {
            self.apply_runtime(e.span, &t, &params);
        }
        State::Unknown
    }

    /// A call of `f` with these argument states (by parameter index).
    fn apply_direct(&mut self, primary: Span, f: FuncId, args: &[State], name: &str) -> State {
        let summaries = self.summaries;
        let Some(sum) = summaries.get(&f) else {
            return State::Unknown;
        };
        for read in &sum.reads {
            let state = args.get(read.param).cloned().unwrap_or(State::Unknown);
            self.check_read(primary, read, &state);
        }
        self.apply_ret(&sum.ret, args, primary, name)
    }

    /// A call of a function value of type `t`: it may read every
    /// relationship its parameters can reach.
    fn apply_runtime(&mut self, primary: Span, t: &Type, args: &[State]) {
        let Type::Fn { params, .. } = t else {
            return;
        };
        for (i, pt) in params.iter().enumerate() {
            let Some(model) = self.model_in(pt) else {
                continue;
            };
            let state = args.get(i).cloned().unwrap_or(State::Unknown);
            let name = self.typed.types[model.0 as usize].name.to_string();
            let mut paths = Vec::new();
            self.reachable(model, &mut vec![], &mut Vec::new(), &mut paths);
            for path in paths {
                let read = ParamRead {
                    param: i,
                    param_name: name.clone(),
                    path,
                    span: primary,
                    func_name: self.func_name.clone(),
                    runtime: true,
                };
                self.check_read(primary, &read, &state);
            }
        }
    }

    /// Every relationship path from `model`, each stopping before it would
    /// revisit a model.
    fn reachable(
        &self,
        model: DefId,
        seen: &mut Vec<DefId>,
        prefix: &mut Vec<String>,
        out: &mut Vec<Vec<String>>,
    ) {
        let Some(info) = self.typed.models.get(&model) else {
            return;
        };
        seen.push(model);
        for rel in &info.relations {
            let stored = format!("{rel}_id");
            let target = self
                .typed
                .record(model)
                .and_then(|r| r.fields.iter().find(|f| f.name == stored))
                .and_then(|f| match f.ty.without_none() {
                    Type::Named(id, ..) => match self.typed.res.model_types.get(id) {
                        Some(crate::pipeline::sema::resolve::ModelRole::Id { model }) => {
                            Some(*model)
                        }
                        _ => None,
                    },
                    _ => None,
                });
            let Some(target) = target else { continue };
            if seen.contains(&target) {
                continue;
            }
            prefix.push(rel.clone());
            out.push(prefix.clone());
            self.reachable(target, seen, prefix, out);
            prefix.pop();
        }
        seen.pop();
    }

    /// The callee reads `read` of an argument in this state: an error if the
    /// argument lacks the load, or a read of this function's own parameter.
    fn check_read(&mut self, primary: Span, read: &ParamRead, state: &State) {
        match state {
            State::Fixed(f) => {
                let mut node = &f.loads;
                for (k, step) in read.path.iter().enumerate() {
                    match node.0.get(step) {
                        Some(n) => node = n,
                        None => {
                            let shown =
                                format!("{}.{}", read.param_name, read.path[..=k].join("."));
                            let label = self.read_label(read);
                            self.emit(
                                primary,
                                shown,
                                f,
                                &read.path[..=k],
                                Some((read.span, label)),
                                read.span,
                            );
                            return;
                        }
                    }
                }
            }
            State::Param(p) => {
                let mut node = &p.extra;
                let covered = read.path.iter().all(|step| match node.0.get(step) {
                    Some(n) => {
                        node = n;
                        true
                    }
                    None => false,
                });
                if covered {
                    return;
                }
                let mut path = p.path.clone();
                path.extend(read.path.iter().cloned());
                self.add_read(ParamRead {
                    param: p.index,
                    param_name: self.param_names.get(p.index).cloned().unwrap_or_default(),
                    path,
                    span: primary,
                    func_name: self.func_name.clone(),
                    runtime: read.runtime,
                });
            }
            State::Bottom | State::Unknown => {}
        }
    }

    fn read_label(&self, read: &ParamRead) -> String {
        let path = format!("{}.{}", read.param_name, read.path.join("."));
        if read.runtime {
            format!(
                "`{}` calls a function chosen at runtime, which may read `{path}`",
                read.func_name
            )
        } else {
            format!("`{}` reads `{path}`", read.func_name)
        }
    }

    /// The state of a call's value: the callee's return state.
    fn apply_ret(&self, ret: &State, args: &[State], call: Span, name: &str) -> State {
        match ret {
            State::Fixed(f) => {
                let mut f = f.clone();
                f.origin = Rc::new(Origin {
                    span: f.origin.span,
                    kind: f.origin.kind,
                    via: Some((call, name.to_string())),
                });
                State::Fixed(f)
            }
            State::Param(p) => {
                let mut s = args.get(p.index).cloned().unwrap_or(State::Unknown);
                for step in &p.path {
                    s = descend(&s, step);
                }
                for path in p.extra.paths() {
                    s = s.with_load(&path);
                }
                s
            }
            other => other.clone(),
        }
    }

    /// Report a read of `missing` (relationships from `f`'s value) that `f`
    /// doesn't load. `read` is the label for where it is read, when that is
    /// not the primary span, and the key that makes the pair unique.
    pub(super) fn emit(
        &mut self,
        primary: Span,
        shown: String,
        f: &Fixed,
        missing: &[String],
        read: Option<(Span, String)>,
        read_key: Span,
    ) {
        if !self.reported.insert((f.origin.span, read_key)) {
            return;
        }
        let root = self.typed.types[f.root.0 as usize].name.to_string();
        let mut full = vec![root.clone()];
        full.extend(f.path.iter().cloned());
        full.extend(missing.iter().cloned());
        let path = full.join(".");
        let (label, help) = match f.origin.kind {
            OriginKind::Query => (
                format!("this `{root}` comes from this query"),
                format!("add `.load({path})` to that query"),
            ),
            OriginKind::Add => (
                format!("this `{root}` comes from `session.add`, which loads nothing"),
                format!("query the row again with `.load({path})`"),
            ),
            OriginKind::Update => (
                format!("this `{root}` comes from `session.update`, which loads nothing"),
                format!("query the row again with `.load({path})`"),
            ),
            OriginKind::Field | OriginKind::Global | OriginKind::Lookup => {
                let what = match f.origin.kind {
                    OriginKind::Field => "a record field",
                    OriginKind::Global => "a top-level value",
                    _ => "a lookup",
                };
                (
                    format!("this `{root}` comes from {what}, which loads nothing"),
                    format!("query the row with `.load({path})` and read it there"),
                )
            }
        };
        let message = format!("`{shown}` isn't loaded");
        // Reading `post.author` and `post.author.team` is one mistake.
        if self
            .diags
            .iter()
            .any(|d| d.span == primary && d.message == message)
        {
            return;
        }
        let mut d = Diagnostic::error(primary, message);
        if let Some((span, text)) = read {
            d = if span == primary {
                d.with_primary_label(text)
            } else {
                d.with_label(span, text)
            };
        }
        if let Some((call, callee)) = &f.origin.via {
            d = d.with_label(*call, format!("these `{root}` rows come from `{callee}`"));
        }
        d = d
            .with_label(f.origin.span, label)
            .with_note(format!("help: {help}"));
        let rel = missing.last().map_or("", String::as_str);
        self.diags.push(d.with_note(relation_id_note(rel)));
    }
}

/// The value of reading relationship `rel` of a value in state `s`, without
/// recording a read (the callee's reads are checked at the call).
fn descend(s: &State, rel: &str) -> State {
    match s {
        State::Fixed(f) => match f.loads.0.get(rel) {
            Some(sub) => {
                let mut path = f.path.clone();
                path.push(rel.to_string());
                State::Fixed(Fixed {
                    loads: sub.clone(),
                    origin: f.origin.clone(),
                    root: f.root,
                    path,
                })
            }
            None => State::Unknown,
        },
        State::Param(p) => {
            let mut path = p.path.clone();
            path.push(rel.to_string());
            State::Param(ParamState {
                index: p.index,
                path,
                extra: p.extra.0.get(rel).cloned().unwrap_or_default(),
            })
        }
        State::Bottom | State::Unknown => State::Unknown,
    }
}
