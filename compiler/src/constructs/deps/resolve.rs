//! Resolving dependencies: for each (`Router(...)` call, member), apply the
//! Router's, the group's and the member's lists (the closest wins by provided
//! type), then walk what the member and each dependency ask for. Reports
//! duplicates, missing dependencies, loops and an app-scoped dependency that
//! needs a request-scoped one, and stores each creation plan in
//! `Typed::deps.plans`.

use std::collections::HashSet;

use crate::constructs::orm::resolve::is_model;
use crate::constructs::web::check::is_group;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::typed::Typed;
use crate::pipeline::sema::types::Type;

use super::check::{scope_of, DepScope};
use super::is_dependency;
use super::layers::DepList;

/// The dependencies one (site, member) pair can use, and where to point.
struct Layers {
    /// What each type comes from; a later layer replaced an earlier entry.
    providers: Vec<(Type, FuncId)>,
    /// The `Router` of the call, if there is one.
    router: Option<Span>,
    /// The member's name as written: `posts.like`.
    member: String,
    /// The Router's list isn't a literal (reported): say nothing is missing.
    quiet: bool,
}

/// What is asking for a dependency.
#[derive(Clone, Copy)]
enum Asker {
    Member,
    Guard(FuncId),
    Dep(FuncId),
}

/// Where the walk is: the dependencies being created, and the parameters
/// that led there.
#[derive(Default)]
struct Walk {
    stack: Vec<FuncId>,
    chain: Vec<(Span, String)>,
    plan: Vec<FuncId>,
}

/// One Router call to resolve against: its number, `Router` span, `groups=`,
/// its list, and whether the list is unreadable.
type Case = (
    usize,
    Option<Span>,
    Option<Vec<FuncId>>,
    DepList,
    DepList,
    bool,
);

/// Errors already reported, so one mistake in a shared dependency is said
/// once, not once per member and Router.
type Seen = HashSet<(Span, String)>;

impl Checker<'_> {
    /// Resolve every member against every `Router(...)` call. Runs after
    /// every declaration is checked.
    pub(crate) fn resolve_dependencies(&mut self) {
        let mut seen: Seen = HashSet::new();
        self.duplicate_providers(&mut seen);
        let members = self.dependency_members();
        if members.is_empty() {
            return;
        }
        let sites = self.typed.deps.sites.clone();
        let mut cases: Vec<Case> = sites
            .iter()
            .enumerate()
            .map(|(i, s)| {
                (
                    i,
                    Some(s.span),
                    s.groups.clone(),
                    s.deps.clone(),
                    s.guards.clone(),
                    !s.literal,
                )
            })
            .collect();
        if cases.is_empty() {
            cases.push((0, None, None, DepList::new(), DepList::new(), false));
        }
        for (site, router, groups, router_deps, router_guards, quiet) in cases {
            for &(m, g) in &members {
                if groups.as_ref().is_some_and(|gs| !gs.contains(&g)) {
                    continue;
                }
                let mut providers: Vec<(Type, FuncId)> = Vec::new();
                let layers = [
                    router_deps.clone(),
                    self.typed.deps.groups.get(&g).cloned().unwrap_or_default(),
                    self.typed.deps.members.get(&m).cloned().unwrap_or_default(),
                ];
                for (dep, _) in layers.iter().flatten() {
                    let Some(ret) = self.provided(*dep) else {
                        continue;
                    };
                    match providers.iter_mut().find(|(t, _)| *t == ret) {
                        Some(slot) => slot.1 = *dep,
                        None => providers.push((ret, *dep)),
                    }
                }
                let cx = Layers {
                    providers,
                    router,
                    quiet,
                    member: self.member_name(m),
                };
                let mut walk = Walk::default();
                let mut chain: Vec<FuncId> = Vec::new();
                let layers = [
                    router_guards.clone(),
                    self.typed
                        .deps
                        .group_guards
                        .get(&g)
                        .cloned()
                        .unwrap_or_default(),
                    self.typed
                        .deps
                        .member_guards
                        .get(&m)
                        .cloned()
                        .unwrap_or_default(),
                ];
                for (guard, _) in layers.iter().flatten() {
                    if !chain.contains(guard) {
                        chain.push(*guard);
                    }
                }
                // A guard's parameters are made before `load`'s.
                for &guard in &chain {
                    for (span, ty) in self.guard_params(guard) {
                        self.walk_param(&cx, Asker::Guard(guard), span, &ty, &mut walk, &mut seen);
                    }
                }
                self.typed.deps.guards.insert((site, m), chain);
                for (span, ty) in self.dependency_params(m, g) {
                    self.walk_param(&cx, Asker::Member, span, &ty, &mut walk, &mut seen);
                }
                self.typed.deps.plans.insert((site, m), walk.plan);
            }
        }
    }

    /// What guard `f` asks for: every parameter, `Json` ones included.
    fn guard_params(&self, f: FuncId) -> Vec<(Span, Type)> {
        let decl = self.typed.res.func_decl(self.module, f);
        let Some(sig) = &self.typed.sigs[f.0 as usize] else {
            return Vec::new();
        };
        sig.params
            .iter()
            .filter(|p| !p.ty.is_error())
            .map(|p| (p.span.unwrap_or(decl.name.span), p.ty.clone()))
            .collect()
    }

    /// The type dependency `f` provides.
    fn provided(&self, f: FuncId) -> Option<Type> {
        let sig = self.typed.sigs[f.0 as usize].as_ref()?;
        (!sig.ret.is_error()).then(|| sig.ret.clone())
    }

    /// Every `detail`, `action` and `listing` that has a group, with it.
    fn dependency_members(&self) -> Vec<(FuncId, FuncId)> {
        let module = self.module;
        let mut out = Vec::new();
        for i in 0..self.typed.res.func_locs.len() {
            let f = FuncId(i as u32);
            let decl = self.typed.res.func_decl(module, f);
            let Some(form) = &decl.form else { continue };
            let word = form.word.name.as_str();
            if decl.head != DeclHead::Form
                || is_group(decl)
                || is_model(decl)
                || is_dependency(decl)
                || !matches!(word, "detail" | "action" | "listing")
                || !self.typed.res.scopes[self.typed.res.func_module(f)]
                    .forms
                    .contains(word)
            {
                continue;
            }
            if let Some(g) = self.group_of(decl) {
                out.push((f, g));
            }
        }
        out
    }

    fn member_name(&self, m: FuncId) -> String {
        let decl = self.typed.res.func_decl(self.module, m);
        let parts: Vec<&str> = decl
            .form
            .iter()
            .flat_map(|f| f.path.parts.iter().map(|p| p.name.as_str()))
            .collect();
        parts.join(".")
    }

    /// What member `m` asks for, in first-need order: the dependency
    /// parameters of its group's `load` (if it has an object), then its own
    /// typed parameters that aren't decoded (`Json`).
    fn dependency_params(&self, m: FuncId, g: FuncId) -> Vec<(Span, Type)> {
        let decl = self.typed.res.func_decl(self.module, m);
        let Some(sig) = &self.typed.sigs[m.0 as usize] else {
            return Vec::new();
        };
        let has_object = decl
            .params
            .iter()
            .flatten()
            .next()
            .is_some_and(|p| p.ty.is_none() && p.default.is_none());
        let load: Vec<(Span, Type)> = match self.typed.groups.get(&g) {
            Some(info) if has_object => info
                .load_dep_spans
                .iter()
                .copied()
                .zip(info.load_deps.iter().cloned())
                .filter(|(_, t)| !t.is_error())
                .collect(),
            _ => Vec::new(),
        };
        let own = decl
            .params
            .iter()
            .flatten()
            .filter(|p| p.default.is_none())
            .zip(&sig.params)
            .filter(|(p, s)| p.ty.is_some() && !s.ty.is_error() && !self.typed.is_json(&s.ty))
            .map(|(p, s)| (p.name.span, s.ty.clone()));
        load.into_iter().chain(own).collect()
    }

    /// One parameter asking for a `ty`.
    fn walk_param(
        &mut self,
        cx: &Layers,
        asker: Asker,
        span: Span,
        ty: &Type,
        walk: &mut Walk,
        seen: &mut Seen,
    ) {
        if ty.is_error() {
            return;
        }
        let Some(&(_, g)) = cx.providers.iter().find(|(t, _)| t == ty) else {
            // `Request` comes from `web` when nothing listed provides it.
            if is_request(&self.typed, ty) {
                if let Asker::Dep(d) = asker {
                    let d_decl = self.typed.res.func_decl(self.module, d);
                    if scope_of(d_decl) == Some(DepScope::App)
                        && seen.insert((span, "scope".to_string()))
                    {
                        self.err(
                            Diagnostic::error(
                                d_decl.name.span,
                                format!(
                                    "the app-scoped `{}` needs `{ty}`, which is request-scoped",
                                    d_decl.name.name
                                ),
                            )
                            .with_primary_label("app-scoped")
                            .with_label(span, format!("the request provides `{ty}` per request"))
                            .with_note(
                                "an app-scoped value is made once, so it would keep the first request's; make this dependency request-scoped",
                            ),
                        );
                    }
                }
                return;
            }
            if !cx.quiet && seen.insert((span, format!("missing {ty}"))) {
                self.report_missing(cx, asker, span, ty, walk);
            }
            return;
        };
        let g_name = self.typed.res.func_decl(self.module, g).name.name.clone();
        if let Some(pos) = walk.stack.iter().position(|&d| d == g) {
            let Asker::Dep(closer) = asker else { return };
            let decl = self.typed.res.func_decl(self.module, closer);
            if seen.insert((decl.name.span, "loop".to_string())) {
                let mut names: Vec<String> = walk.stack[pos..]
                    .iter()
                    .map(|&d| self.typed.res.func_decl(self.module, d).name.name.clone())
                    .collect();
                names.push(g_name.clone());
                self.err(
                    Diagnostic::error(
                        decl.name.span,
                        format!("`{}` needs itself through a loop", decl.name.name),
                    )
                    .with_primary_label(format!("this closes the loop through `{g_name}`"))
                    .with_label(span, format!("asks for `{ty}`, which `{g_name}` provides"))
                    .with_note(format!("the chain is {}", names.join(" -> "))),
                );
            }
            return;
        }
        if let Asker::Dep(d) = asker {
            let d_decl = self.typed.res.func_decl(self.module, d);
            let g_decl = self.typed.res.func_decl(self.module, g);
            if scope_of(d_decl) == Some(DepScope::App)
                && scope_of(g_decl) == Some(DepScope::Request)
                && seen.insert((span, "scope".to_string()))
            {
                self.err(
                    Diagnostic::error(
                        d_decl.name.span,
                        format!(
                            "the app-scoped `{}` needs `{ty}`, which is request-scoped",
                            d_decl.name.name
                        ),
                    )
                    .with_primary_label("app-scoped")
                    .with_label(span, format!("`{g_name}` provides `{ty}` per request"))
                    .with_note(
                        "an app-scoped value is made once, so it would keep the first request's; make this dependency request-scoped, or the other `scope=Scope.App`",
                    ),
                );
            }
        }
        if walk.plan.contains(&g) {
            return;
        }
        let params: Vec<(Span, Type)> = {
            let decl = self.typed.res.func_decl(self.module, g);
            self.typed.sigs[g.0 as usize]
                .as_ref()
                .map(|s| {
                    s.params
                        .iter()
                        .map(|p| (p.span.unwrap_or(decl.name.span), p.ty.clone()))
                        .collect()
                })
                .unwrap_or_default()
        };
        walk.stack.push(g);
        walk.chain
            .push((span, format!("`{g_name}` provides `{ty}` here")));
        for (pspan, pty) in params {
            self.walk_param(cx, Asker::Dep(g), pspan, &pty, walk, seen);
        }
        walk.chain.pop();
        walk.stack.pop();
        walk.plan.push(g);
    }

    fn report_missing(&mut self, cx: &Layers, asker: Asker, span: Span, ty: &Type, walk: &Walk) {
        let who = match asker {
            Asker::Member => format!("`{}`", cx.member),
            Asker::Guard(g) => format!(
                "the guard `{}`",
                self.typed.res.func_decl(self.module, g).name.name
            ),
            Asker::Dep(d) => format!("`{}`", self.typed.res.func_decl(self.module, d).name.name),
        };
        let mut d = Diagnostic::error(span, format!("nothing provides `{ty}`"))
            .with_primary_label(format!("{who} needs a `{ty}`"));
        for (s, text) in &walk.chain {
            d = d.with_label(*s, text.clone());
        }
        if let Some(r) = cx.router {
            d = d.with_label(
                r,
                "no `dependencies=` of this Router, its group or the member provides it",
            );
        }
        d = d.with_note(format!(
            "a parameter whose type isn't `Json` is a dependency; list one that returns `{ty}` in `dependencies=` of the Router, the group or `{}`",
            cx.member
        ));
        self.err(d);
    }

    /// Two entries of one list that provide the same type: reported on the
    /// second.
    fn duplicate_providers(&mut self, seen: &mut Seen) {
        let mut lists: Vec<DepList> = self
            .typed
            .deps
            .sites
            .iter()
            .map(|s| s.deps.clone())
            .collect();
        let mut groups: Vec<_> = self.typed.deps.groups.iter().collect();
        groups.sort_by_key(|(f, _)| f.0);
        lists.extend(groups.into_iter().map(|(_, l)| l.clone()));
        let mut members: Vec<_> = self.typed.deps.members.iter().collect();
        members.sort_by_key(|(f, _)| f.0);
        lists.extend(members.into_iter().map(|(_, l)| l.clone()));
        for list in lists {
            let mut firsts: Vec<(Type, Span)> = Vec::new();
            for (f, span) in list {
                let Some(ty) = self.provided(f) else { continue };
                match firsts.iter().find(|(t, _)| *t == ty) {
                    Some(&(_, first)) => {
                        if seen.insert((span, "duplicate".to_string())) {
                            let name = self.typed.res.func_decl(self.module, f).name.name.clone();
                            self.err(
                                Diagnostic::error(
                                    span,
                                    format!("two dependencies in this list provide `{ty}`"),
                                )
                                .with_primary_label(format!("`{name}` is the second"))
                                .with_label(first, "the first")
                                .with_note(
                                    "keep one; a group or a member may list another to replace it for its own endpoints",
                                ),
                            );
                        }
                    }
                    None => firsts.push((ty, span)),
                }
            }
        }
    }
}

/// Whether `ty` is `web`'s `Request`, which the request itself provides.
pub(crate) fn is_request(typed: &Typed, ty: &Type) -> bool {
    match ty {
        Type::Named(id, name, _) => {
            &**name == "Request"
                && typed.res.modules[typed.res.type_module(*id)].name == "legacy_web"
        }
        _ => false,
    }
}
