//! What the load analysis knows about a value: which relationships of a model
//! value are loaded, and where the value came from.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::driver::span::Span;
use crate::pipeline::sema::types::DefId;

/// A tree of relationship paths: `author` with `team` below it means
/// `.load(Post.author.team)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadTree(pub BTreeMap<String, LoadTree>);

impl LoadTree {
    /// Add the path (and every prefix of it).
    pub fn insert(&mut self, path: &[String]) {
        if let Some((first, rest)) = path.split_first() {
            self.0.entry(first.clone()).or_default().insert(rest);
        }
    }

    /// Every path from the top to a leaf.
    pub fn paths(&self) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        for (name, sub) in &self.0 {
            if sub.0.is_empty() {
                out.push(vec![name.clone()]);
            }
            for mut rest in sub.paths() {
                rest.insert(0, name.clone());
                out.push(rest);
            }
        }
        out
    }

    /// Only what both trees load.
    pub fn intersect(&self, other: &LoadTree) -> LoadTree {
        let mut out = BTreeMap::new();
        for (name, a) in &self.0 {
            if let Some(b) = other.0.get(name) {
                out.insert(name.clone(), a.intersect(b));
            }
        }
        LoadTree(out)
    }
}

/// Where a value with fixed loads came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginKind {
    /// `session.query(M)...`
    Query,
    /// `session.add(...)`
    Add,
    /// `session.update(...)`
    Update,
    /// A record field.
    Field,
    /// A top-level value.
    Global,
    /// A lookup that isn't a list index.
    Lookup,
}

/// The place a value's loads were decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub span: Span,
    pub kind: OriginKind,
    /// The call, in the function being walked, that returned the value, and
    /// the callee's name as written (`dao.replies`).
    pub via: Option<(Span, String)>,
}

/// A value whose loads are known: what is loaded, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixed {
    pub loads: LoadTree,
    pub origin: Rc<Origin>,
    /// The model the origin produced, and the relationships crossed from it
    /// to reach this value (empty for the origin's own rows).
    pub root: DefId,
    pub path: Vec<String>,
}

/// A value reached from parameter `index` of the function being walked, by
/// reading `path`, plus relationships that this function loaded on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamState {
    pub index: usize,
    pub path: Vec<String>,
    pub extra: LoadTree,
}

/// The loads of a model value, or of a list or optional of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// No value (`None`, `[]`): the identity of a merge.
    Bottom,
    /// Not a model value, or nothing is known about it: reading it is fine.
    Unknown,
    Fixed(Fixed),
    Param(ParamState),
}

impl State {
    /// The state of a value that is either `self` or `other`.
    pub fn merge(&self, other: &State) -> State {
        match (self, other) {
            (State::Bottom, s) | (s, State::Bottom) => s.clone(),
            (State::Fixed(a), State::Fixed(b)) => {
                let both = a.loads.intersect(&b.loads);
                // Keep the origin of a side that lacks something, so the
                // error points at the value that is missing the load.
                let mut out = if both == a.loads {
                    a.clone()
                } else {
                    b.clone()
                };
                out.loads = both;
                State::Fixed(out)
            }
            (State::Param(a), State::Param(b)) if a.index == b.index && a.path == b.path => {
                State::Param(ParamState {
                    index: a.index,
                    path: a.path.clone(),
                    extra: a.extra.intersect(&b.extra),
                })
            }
            // A parameter mixed with anything else: nothing loaded.
            _ => State::Unknown,
        }
    }

    /// The state after `.load(path)`.
    pub fn with_load(&self, path: &[String]) -> State {
        match self {
            State::Fixed(f) => {
                let mut f = f.clone();
                f.loads.insert(path);
                State::Fixed(f)
            }
            State::Param(p) => {
                let mut p = p.clone();
                p.extra.insert(path);
                State::Param(p)
            }
            other => other.clone(),
        }
    }
}

/// A read of a relationship from a parameter, for the callers to check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamRead {
    pub param: usize,
    /// The parameter's name, or the model's for a function value.
    pub param_name: String,
    /// The relationships crossed, ending with the one read.
    pub path: Vec<String>,
    /// The read, or the call that passes the value on, in `func_name`.
    pub span: Span,
    pub func_name: String,
    /// Assumed, because the function called is a value chosen at runtime.
    pub runtime: bool,
}

/// What one function does with loads, for the callers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FnSummary {
    /// Every relationship the function reads from a parameter.
    pub reads: Vec<ParamRead>,
    /// The loads of what the function returns: fixed with an origin, or the
    /// same as a parameter plus extra loads.
    pub ret: State,
}
