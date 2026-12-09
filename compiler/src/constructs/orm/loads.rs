//! The load analysis: a pass after the checker that follows which
//! relationships each model value has loaded, and reports reading one that
//! isn't (`post.author` on a post whose query didn't `.load(Post.author)`).
//!
//! The walk is inside one function. Queries start with nothing loaded and each
//! `.load` adds paths; bindings, `if`/`match` merges (only what both branches
//! load), list literals and comprehensions, indexing, list methods and
//! lambdas pass the state along. Ouro has no loop statements, so there is
//! nothing to walk twice. Values from record fields, globals, lookups,
//! `session.add` and `session.update` have nothing loaded. A value from a
//! parameter is not an error here: the read is recorded in the function's
//! [`FnSummary`], for the callers to check. Calls into user functions give
//! back nothing known.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::constructs::orm::load_state::*;
use crate::constructs::orm::query::QueryOp;
use crate::constructs::orm::session::SessionOp;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::{FuncId, LocalId, Res};
use crate::pipeline::sema::typed::{CallKind, ListMethod, Typed};
use crate::pipeline::sema::types::{DefId, Type};

pub(super) type Env = HashMap<LocalId, State>;

pub(super) struct Walker<'a> {
    pub typed: &'a Typed,
    pub module: &'a Module,
    /// The summaries computed so far (all empty on the first pass).
    pub summaries: &'a HashMap<FuncId, FnSummary>,
    pub env: Env,
    pub diags: Vec<Diagnostic>,
    /// The (origin, read) pairs already reported.
    pub reported: HashSet<(Span, Span)>,
    pub reads: Vec<ParamRead>,
    pub ret: State,
    /// The function being walked: its name and its parameters' names.
    pub func_name: String,
    pub param_names: Vec<String>,
}

impl Walker<'_> {
    pub(super) fn function(&mut self, decl: &Decl) {
        self.env.clear();
        self.func_name = decl.name.name.clone();
        self.param_names = decl
            .params
            .iter()
            .flatten()
            .map(|p| p.name.name.clone())
            .collect();
        for (index, p) in decl.params.iter().flatten().enumerate() {
            if let Some(&id) = self.typed.res.bindings.get(&p.name.span) {
                let state = State::Param(ParamState {
                    index,
                    path: Vec::new(),
                    extra: LoadTree::default(),
                });
                self.env.insert(id, state);
            }
        }
        if let Some(body) = &decl.body {
            self.block(body);
        }
        if let Some(init) = &decl.init {
            let s = self.expr(init);
            self.ret = self.ret.merge(&s);
        }
        // The settings of a detail or action (`available=`, `disabled=`) read
        // the object like the body does.
        if decl
            .form
            .as_ref()
            .is_some_and(|f| matches!(f.word.name.as_str(), "detail" | "action"))
        {
            for p in decl.params.iter().flatten() {
                if let Some(default) = &p.default {
                    self.expr(default);
                }
            }
        }
    }

    // ---- statements ----

    /// Walk a block; true if it always ends in a `return` or `raise`.
    fn block(&mut self, block: &Block) -> bool {
        let mut diverges = false;
        for s in &block.stmts {
            diverges = self.stmt(s);
        }
        diverges
    }

    fn stmt(&mut self, s: &Stmt) -> bool {
        match &s.kind {
            StmtKind::Let {
                target,
                value,
                except,
                ..
            } => {
                let state = self.expr(value);
                if let Some(ex) = except {
                    self.block(&ex.block);
                }
                self.bind_target(target, state);
                false
            }
            StmtKind::Return(value) => {
                if let Some(e) = value {
                    let state = self.expr(e);
                    self.ret = self.ret.merge(&state);
                }
                true
            }
            StmtKind::Raise(value) => {
                if let Some(e) = value {
                    self.expr(e);
                }
                true
            }
            StmtKind::Expr(e) => {
                self.expr(e);
                false
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                let base = self.env.clone();
                let mut outs: Vec<Env> = Vec::new();
                for b in branches {
                    self.env = base.clone();
                    self.expr(&b.cond);
                    if !self.block(&b.body) {
                        outs.push(std::mem::take(&mut self.env));
                    }
                }
                self.env = base.clone();
                let else_diverges = match else_body {
                    Some(b) => self.block(b),
                    None => false,
                };
                if !else_diverges {
                    outs.push(std::mem::take(&mut self.env));
                }
                self.join(base, outs)
            }
            StmtKind::Match { scrutinee, arms } => {
                let state = self.expr(scrutinee);
                let base = self.env.clone();
                let mut outs: Vec<Env> = Vec::new();
                for arm in arms {
                    self.env = base.clone();
                    self.bind_pattern(&arm.pattern, &state);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    if !self.block(&arm.body) {
                        outs.push(std::mem::take(&mut self.env));
                    }
                }
                self.join(base, outs)
            }
            StmtKind::Try { body, arms, .. } => {
                let base = self.env.clone();
                let mut outs: Vec<Env> = Vec::new();
                if !self.block(body) {
                    outs.push(std::mem::take(&mut self.env));
                }
                for arm in arms {
                    self.env = base.clone();
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    if !self.block(&arm.body) {
                        outs.push(std::mem::take(&mut self.env));
                    }
                }
                self.join(base, outs)
            }
            StmtKind::Yield { value, target, .. } => {
                let state = self.expr(value);
                if let Some(t) = target {
                    self.bind_target(t, state);
                }
                false
            }
            StmtKind::With {
                call, name, body, ..
            } => {
                self.expr(call);
                self.bind_target(name, State::Unknown);
                self.block(body)
            }
            StmtKind::Pass | StmtKind::Error => false,
        }
    }

    /// Merge the environments of the branches that fall through. Returns
    /// true if none do.
    fn join(&mut self, base: Env, outs: Vec<Env>) -> bool {
        let Some((first, rest)) = outs.split_first() else {
            self.env = base;
            return true;
        };
        let mut merged = first.clone();
        for o in rest {
            for (id, s) in o {
                match merged.get(id) {
                    Some(m) => {
                        let m = m.merge(s);
                        merged.insert(*id, m);
                    }
                    None => {
                        merged.insert(*id, s.clone());
                    }
                }
            }
        }
        self.env = merged;
        false
    }

    fn bind_target(&mut self, target: &BindTarget, state: State) {
        for id in target.idents() {
            self.bind(&id.span, state.clone());
        }
    }

    fn bind(&mut self, span: &Span, state: State) {
        if let Some(&id) = self.typed.res.bindings.get(span) {
            self.env.insert(id, state);
        }
    }

    /// Every name a pattern binds gets the scrutinee's state, when it holds
    /// models.
    fn bind_pattern(&mut self, p: &Pattern, state: &State) {
        match &p.kind {
            PatternKind::Binding(id) => self.bind_checked(id, state),
            PatternKind::As { pat, name } => {
                self.bind_checked(name, state);
                self.bind_pattern(pat, state);
            }
            PatternKind::Paren(inner) => self.bind_pattern(inner, state),
            PatternKind::Or(alts) => alts.iter().for_each(|a| self.bind_pattern(a, state)),
            PatternKind::Tuple(items) => items.iter().for_each(|a| self.bind_pattern(a, state)),
            PatternKind::List { items, rest } => {
                items.iter().for_each(|a| self.bind_pattern(a, state));
                if let Some(name) = rest.as_ref().and_then(|r| r.name.as_ref()) {
                    self.bind_checked(name, state);
                }
            }
            PatternKind::Ctor { args, .. } => {
                for a in args.iter().flatten() {
                    self.bind_pattern(&a.pat, state);
                }
            }
            _ => {}
        }
    }

    fn bind_checked(&mut self, id: &Ident, state: &State) {
        let Some(&local) = self.typed.res.bindings.get(&id.span) else {
            return;
        };
        let holds_model = self
            .typed
            .local_types
            .get(local.0 as usize)
            .is_some_and(|t| self.model_in(t).is_some());
        let s = if holds_model {
            state.clone()
        } else {
            State::Unknown
        };
        self.env.insert(local, s);
    }

    // ---- expressions ----

    /// The model a type is, or a list or optional of.
    pub(super) fn model_in(&self, t: &Type) -> Option<DefId> {
        match t {
            Type::Optional(inner) | Type::List(inner) => self.model_in(inner),
            Type::Named(id, _, _) if self.typed.models.contains_key(id) => Some(*id),
            _ => None,
        }
    }

    /// A value with nothing loaded, if `e` holds models.
    fn nothing_loaded(&self, e: &Expr, kind: OriginKind) -> State {
        match self
            .typed
            .expr_types
            .get(&e.span)
            .and_then(|t| self.model_in(t))
        {
            Some(root) => State::Fixed(Fixed {
                loads: LoadTree::default(),
                origin: Rc::new(Origin {
                    span: e.span,
                    kind,
                    via: None,
                }),
                root,
                path: Vec::new(),
            }),
            None => State::Unknown,
        }
    }

    pub(super) fn expr(&mut self, e: &Expr) -> State {
        match &e.kind {
            ExprKind::None => State::Bottom,
            ExprKind::Name(_) => match self.typed.res.uses.get(&e.span) {
                Some(Res::Local(id)) => self.env.get(id).cloned().unwrap_or(State::Unknown),
                Some(Res::Value(_)) => self.nothing_loaded(e, OriginKind::Global),
                _ => State::Unknown,
            },
            ExprKind::Slice { base, lo, hi } => {
                let b = self.expr(base);
                for x in lo.iter().chain(hi) {
                    self.expr(x);
                }
                b
            }
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Field { base, name } => self.field(e, base, name),
            ExprKind::Index { base, index } => {
                let b = self.expr(base);
                self.expr(index);
                let is_list = self
                    .typed
                    .expr_types
                    .get(&base.span)
                    .is_some_and(|t| matches!(t, Type::List(_)));
                if is_list {
                    b
                } else {
                    self.nothing_loaded(e, OriginKind::Lookup)
                }
            }
            ExprKind::Call { func, args } => self.call(e, func, args),
            ExprKind::Unary { operand, .. } => {
                self.expr(operand);
                State::Unknown
            }
            ExprKind::Binary { op, lhs, rhs, .. } => {
                let a = self.expr(lhs);
                let b = self.expr(rhs);
                if *op == BinOp::Add && self.is_list(e) {
                    a.merge(&b)
                } else {
                    State::Unknown
                }
            }
            ExprKind::List(items) => {
                let mut state = State::Bottom;
                for item in items {
                    let s = self.expr(item);
                    state = state.merge(&s);
                }
                state
            }
            ExprKind::Tuple(items) => {
                items.iter().for_each(|i| {
                    self.expr(i);
                });
                State::Unknown
            }
            ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
                for c in clauses {
                    match c {
                        CompClause::For { target, iter, .. } => {
                            let s = self.expr(iter);
                            for id in target.idents() {
                                self.bind(&id.span, s.clone());
                            }
                        }
                        CompClause::If { cond, .. } => {
                            self.expr(cond);
                        }
                    }
                }
                self.expr(elem)
            }
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                self.expr(cond);
                let a = self.expr(then);
                let b = self.expr(otherwise);
                a.merge(&b)
            }
            ExprKind::Lambda(lam) => {
                self.lambda(lam, &[]);
                State::Unknown
            }
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(x, _) = p {
                        self.expr(x);
                    }
                }
                State::Unknown
            }
            _ => State::Unknown,
        }
    }

    fn is_list(&self, e: &Expr) -> bool {
        matches!(self.typed.expr_types.get(&e.span), Some(Type::List(_)))
    }

    fn field(&mut self, e: &Expr, base: &Expr, name: &Ident) -> State {
        let base_state = self.expr(base);
        if let Some((model, rel)) = self.typed.relation_reads.get(&e.span) {
            return self.relation_read(e, base, name, *model, rel, base_state);
        }
        match self.typed.accesses.get(&e.span) {
            Some(crate::pipeline::sema::typed::Access::Field(..)) => {
                self.nothing_loaded(e, OriginKind::Field)
            }
            _ => State::Unknown,
        }
    }

    /// `base.rel`: the value read is loaded when `base` loaded `rel`.
    fn relation_read(
        &mut self,
        e: &Expr,
        base: &Expr,
        name: &Ident,
        model: DefId,
        rel: &str,
        base_state: State,
    ) -> State {
        match base_state {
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
                None => {
                    self.report(e, base, name, model, rel, &f);
                    State::Unknown
                }
            },
            State::Param(p) => {
                let mut path = p.path.clone();
                path.push(rel.to_string());
                match p.extra.0.get(rel) {
                    Some(sub) => State::Param(ParamState {
                        index: p.index,
                        path,
                        extra: sub.clone(),
                    }),
                    None => {
                        let read = ParamRead {
                            param: p.index,
                            param_name: self.param_names.get(p.index).cloned().unwrap_or_default(),
                            path: path.clone(),
                            span: name.span,
                            func_name: self.func_name.clone(),
                            runtime: false,
                        };
                        self.add_read(read);
                        State::Param(ParamState {
                            index: p.index,
                            path,
                            extra: LoadTree::default(),
                        })
                    }
                }
            }
            State::Bottom | State::Unknown => State::Unknown,
        }
    }

    fn report(&mut self, e: &Expr, base: &Expr, name: &Ident, model: DefId, rel: &str, f: &Fixed) {
        let shown = match &base.kind {
            ExprKind::Name(n) => n.clone(),
            _ => self.typed.types[model.0 as usize].name.to_string(),
        };
        self.emit(
            name.span,
            format!("{shown}.{rel}"),
            f,
            &[rel.to_string()],
            None,
            e.span,
        );
    }

    // ---- calls ----

    fn call(&mut self, e: &Expr, func: &Expr, args: &[Arg]) -> State {
        let kind = self.typed.calls.get(&e.span).cloned();
        let receiver = match &func.kind {
            ExprKind::Field { base, .. } => Some(base.as_ref()),
            _ => None,
        };
        match kind {
            Some(CallKind::Session(op, model)) => {
                if let Some(r) = receiver {
                    self.expr(r);
                }
                self.args(args);
                let origin = match op {
                    SessionOp::Query => OriginKind::Query,
                    SessionOp::Add => OriginKind::Add,
                    SessionOp::Update => OriginKind::Update,
                    SessionOp::Delete => return State::Unknown,
                };
                State::Fixed(Fixed {
                    loads: LoadTree::default(),
                    origin: Rc::new(Origin {
                        span: e.span,
                        kind: origin,
                        via: None,
                    }),
                    root: model,
                    path: Vec::new(),
                })
            }
            Some(CallKind::Query(QueryOp::Map, _)) => {
                // The function sees each row as a loaded-nothing model of
                // the query's own state.
                let elems = receiver.map_or(State::Unknown, |r| self.expr(r));
                for a in args {
                    if let ExprKind::Lambda(lam) = &a.value.kind {
                        self.lambda(lam, std::slice::from_ref(&elems));
                    } else {
                        self.function_arg(ListMethod::Map, &a.value, &elems);
                    }
                }
                State::Unknown
            }
            Some(CallKind::Query(op, _)) => {
                let s = receiver.map_or(State::Unknown, |r| self.expr(r));
                self.args(args);
                match op {
                    QueryOp::Load => {
                        let mut s = s;
                        for c in self.typed.loads.get(&e.span).into_iter().flatten() {
                            let mut path = c.path.clone();
                            path.push(c.field.clone());
                            s = s.with_load(&path);
                        }
                        s
                    }
                    QueryOp::Where
                    | QueryOp::OrderBy
                    | QueryOp::Limit
                    | QueryOp::Offset
                    | QueryOp::Select
                    | QueryOp::All
                    | QueryOp::First => s,
                    _ => State::Unknown,
                }
            }
            Some(CallKind::ListMethod(m)) => {
                let s = receiver.map_or(State::Unknown, |r| self.expr(r));
                self.list_method(m, s, args)
            }
            _ => self.user_call(e, func, receiver, args, kind),
        }
    }

    pub(super) fn args(&mut self, args: &[Arg]) {
        for a in args {
            self.expr(&a.value);
        }
    }

    /// A list method: lambdas are walked with the element's state.
    fn list_method(&mut self, m: ListMethod, elems: State, args: &[Arg]) -> State {
        let mut result = State::Unknown;
        for a in args {
            if let ExprKind::Lambda(lam) = &a.value.kind {
                let params = match m {
                    ListMethod::Fold => vec![State::Unknown, elems.clone()],
                    _ => vec![elems.clone()],
                };
                let body = self.lambda(lam, &params);
                if m == ListMethod::Map {
                    result = body;
                }
            } else {
                let applied = self.function_arg(m, &a.value, &elems);
                if m == ListMethod::Map {
                    result = applied;
                }
            }
        }
        match m {
            ListMethod::Filter | ListMethod::Sorted | ListMethod::SortedBy | ListMethod::Find => {
                elems
            }
            ListMethod::Map => result,
            ListMethod::Fold | ListMethod::Any | ListMethod::All => State::Unknown,
        }
    }

    /// Walk a lambda inline with its parameters in these states (missing ones
    /// are unknown). Returns the state of its body.
    fn lambda(&mut self, lam: &Lambda, params: &[State]) -> State {
        for (i, p) in lam.params.iter().enumerate() {
            let s = params.get(i).cloned().unwrap_or(State::Unknown);
            self.bind(&p.name.span, s);
        }
        self.expr(&lam.body)
    }
}
