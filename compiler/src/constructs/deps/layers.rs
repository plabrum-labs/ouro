//! Collecting the `dependencies=` layers: the `Router(...)` calls in source
//! (each numbered), and the lists on groups and members.
//!
//! Each list is a literal list of dependency names (decision 1 in
//! `docs/plans/deps.md`). `resolve.rs` combines the layers.

use std::collections::{HashMap, HashSet};

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::{FuncId, Res};

use super::is_dependency;

/// A `dependencies=` list: each dependency with where it was written.
pub type DepList = Vec<(FuncId, Span)>;

/// One `Router(...)` call in source. Its number is its index in
/// [`DepInfo::sites`].
#[derive(Clone, Debug)]
pub struct RouterSite {
    /// The `Router` name of the call.
    pub span: Span,
    /// Its `dependencies=` (empty if not written or not a literal).
    pub deps: DepList,
    /// Its `guards=` (empty if not written or not a literal).
    pub guards: DepList,
    /// Its `groups=` if that is a literal list of groups, else every group.
    pub groups: Option<Vec<FuncId>>,
    /// Whether `dependencies=` is a literal list (or absent). If not, an
    /// error is reported and the site's missing dependencies are not.
    pub literal: bool,
}

/// What the checker finds out about dependencies, kept in `Typed::deps`.
#[derive(Clone, Debug, Default)]
pub struct DepInfo {
    /// Each `Router(...)` call, numbered in the order it was checked.
    pub sites: Vec<RouterSite>,
    /// A group's `dependencies=`.
    pub groups: HashMap<FuncId, DepList>,
    /// A member's `dependencies=`.
    pub members: HashMap<FuncId, DepList>,
    /// A group's `guards=`.
    pub group_guards: HashMap<FuncId, DepList>,
    /// A member's `guards=`.
    pub member_guards: HashMap<FuncId, DepList>,
    /// The names written in `guards=` lists, which have the type `Guard`.
    pub guard_names: HashSet<Span>,
    /// The guards already checked.
    pub guards_checked: HashSet<FuncId>,
    /// For each (site number, member), the dependencies to create, in
    /// creation order: first-need, depth-first. Members whose parameters are
    /// all decoded have an empty plan. If the program has no `Router(...)`
    /// call, the members are planned under site `0` with no Router layer.
    pub plans: HashMap<(usize, FuncId), Vec<FuncId>>,
    /// For each (site number, member), the guards to run, in order: the
    /// Router's, then the group's, then the member's, each in list order.
    /// A guard listed at several layers is kept at the outermost.
    pub guards: HashMap<(usize, FuncId), Vec<FuncId>>,
    /// For each (site number, member), the errors the endpoint can answer
    /// with, sorted by status then name (see `guards/errors.rs`).
    pub errors: HashMap<(usize, FuncId), Vec<crate::constructs::guards::errors::EndpointError>>,
}

const LIST_NOTE: &str =
    "write the dependencies' names in square brackets: `dependencies=[config.url, database]`";

impl Checker<'_> {
    /// The dependency that name expression `e` refers to.
    fn dependency_named(&self, e: &Expr) -> Option<FuncId> {
        let Some(Res::Value(f) | Res::Func(f)) = self.typed.res.uses.get(&e.span).copied() else {
            return None;
        };
        is_dependency(self.typed.res.func_decl(self.module, f)).then_some(f)
    }

    /// A `dependencies=` list written as `e`; mistakes are reported.
    /// `check` is whether `e` has not been type-checked yet.
    pub(crate) fn dependency_list(&mut self, e: &Expr, check: bool) -> Option<DepList> {
        let ExprKind::List(items) = &e.kind else {
            if check {
                self.synth(e);
            }
            self.err(
                Diagnostic::error(e.span, "`dependencies=` must be a literal list")
                    .with_primary_label("not a list written out here")
                    .with_note(
                        "the compiler reads the names to work out what each endpoint needs; no variable, call or `+`",
                    )
                    .with_note(LIST_NOTE),
            );
            return None;
        };
        let mut list = DepList::new();
        for item in items {
            if check {
                self.synth(item);
            }
            match self.dependency_named(item) {
                Some(f) => list.push((f, item.span)),
                None => {
                    if !self
                        .typed
                        .expr_types
                        .get(&item.span)
                        .is_some_and(|t| t.is_error())
                    {
                        self.err(
                            Diagnostic::error(item.span, "this isn't a dependency")
                                .with_primary_label("not a `dependency`")
                                .with_note(LIST_NOTE),
                        );
                    }
                }
            }
        }
        Some(list)
    }

    /// Record the `Router(...)` call `call`: number it and read its
    /// `dependencies=` and `groups=`. Called after the call is type-checked.
    pub(crate) fn router_site(&mut self, func: &Expr, args: &[Arg]) {
        if self.typed.deps.sites.iter().any(|s| s.span == func.span) {
            return;
        }
        let mut site = RouterSite {
            span: func.span,
            deps: DepList::new(),
            guards: DepList::new(),
            groups: None,
            literal: true,
        };
        for a in args {
            let Some(name) = &a.name else { continue };
            match name.name.as_str() {
                "dependencies" => {
                    let list = self.dependency_list(&a.value, false);
                    site.literal = list.is_some();
                    site.deps = list.unwrap_or_default();
                }
                "guards" => {
                    site.guards = self.guard_list(&a.value, false).unwrap_or_default();
                }
                "groups" => {
                    if let ExprKind::List(items) = &a.value.kind {
                        let found: Vec<FuncId> = items
                            .iter()
                            .filter_map(|i| match self.typed.res.uses.get(&i.span) {
                                Some(Res::Value(f) | Res::Func(f)) => Some(*f),
                                _ => None,
                            })
                            .collect();
                        if found.len() == items.len() {
                            site.groups = Some(found);
                        }
                    }
                }
                _ => {}
            }
        }
        self.typed.deps.sites.push(site);
    }
}

impl Checker<'_> {
    /// Whether `id` is the `Router` record of the shipped `web` module.
    pub(crate) fn is_web_router(&self, id: crate::pipeline::sema::types::DefId) -> bool {
        self.typed.types[id.0 as usize].name == "Router"
            && self.typed.res.modules[self.typed.res.type_module(id)].name == "legacy_web"
    }
}
