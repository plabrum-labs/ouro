//! Checker rules for lending functions: where `lends` may appear.

use crate::pipeline::tree::{v, Kind};
use std::collections::HashSet;

use crate::constructs::errors::raises::Raised;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::resolve::{FuncId, Item, Res};
use crate::pipeline::sema::types::Type;

impl Checker<'_> {
    /// Why `decl`'s `lends` is not allowed, if it isn't. Only a top-level,
    /// non-generic `def` other than `main` can lend.
    pub(crate) fn lends_misplaced(&self, id: FuncId, decl: v::DeclParts) -> Option<&'static str> {
        if decl.kind() == Kind::Property {
            return Some("a property");
        }
        if let Some(o) = self.typed.res.func_locs[id.0 as usize].owner {
            return Some(if self.typed.contract(o).is_some() {
                "a contract hook"
            } else if self.typed.imp(o).is_some() {
                "a hook of a module or posting"
            } else {
                "a method"
            });
        }
        match decl.kind() {
            _ if self.typed.res.main_func() == Some(id) => Some("`main`"),
            _ if decl.tparams().items().next().is_some() => Some("a generic function"),
            _ => None,
        }
    }

    /// `lends` on something that can't lend.
    pub(crate) fn check_lends_placement(&mut self, id: FuncId, decl: v::DeclParts) {
        let Some(span) = decl.lends().map(|l| l.span()) else {
            return;
        };
        if let Some(what) = self.lends_misplaced(id, decl) {
            self.err(
                Diagnostic::error(span, format!("{what} can't lend"))
                    .with_note("only a top-level `def` that isn't generic can use `lends`"),
            );
        }
    }
}

/// Which paths can reach a point: ones that haven't yielded, and ones that
/// have. Neither means the point is unreachable.
#[derive(Clone, Copy)]
struct Reach {
    no: bool,
    yes: bool,
}

impl Reach {
    const NONE: Reach = Reach {
        no: false,
        yes: false,
    };

    fn join(self, other: Reach) -> Reach {
        Reach {
            no: self.no || other.no,
            yes: self.yes || other.yes,
        }
    }

    fn any(self) -> bool {
        self.no || self.yes
    }
}

/// The path analysis of one lending `def`.
struct Paths {
    diags: Vec<Diagnostic>,
    /// Statements that some path reaches after its `yield`.
    cleanup: HashSet<Span>,
    /// A `yield` somewhere it can't be; don't also say a path has none.
    misplaced: bool,
}

impl Paths {
    fn block(&mut self, b: v::Block, mut r: Reach, banned: Option<&str>) -> Reach {
        for s in b.stmts() {
            r = self.stmt(s, r, banned);
        }
        r
    }

    /// `banned` names the construct the statement is inside of, if it is
    /// somewhere a `yield` can't be.
    fn stmt(&mut self, s: v::Stmt, r: Reach, banned: Option<&str>) -> Reach {
        if !r.any() {
            return r;
        }
        if r.yes {
            self.cleanup.insert(s.span());
        }
        match s {
            v::Stmt::Yield(y) => {
                let yield_span = kw_span(y.kw(), s.span());
                if let Some(why) = banned {
                    self.misplaced = true;
                    self.diags.push(
                        Diagnostic::error(yield_span, format!("`yield` can't be inside {why}"))
                            .with_note(
                            "`yield` goes at the top of the function, or in an `if` or `match` arm",
                        ),
                    );
                } else if r.yes {
                    self.diags.push(
                        Diagnostic::error(yield_span, "this function can `yield` twice")
                            .with_note("a lending function yields exactly once on every path"),
                    );
                }
                Reach {
                    no: false,
                    yes: true,
                }
            }
            // A `return` of a call may be `return g(...)`; the `return`
            // rule in `lending_return` checks that `g` lends.
            v::Stmt::Return(ret)
                if ret
                    .value()
                    .is_some_and(|e| matches!(strip_parens(e), v::Expr::Call(_))) =>
            {
                if let Some(why) = banned {
                    self.diags.push(Diagnostic::error(
                        s.span(),
                        format!("`return` can't be inside {why} in a lending function"),
                    ));
                } else if r.yes {
                    self.diags.push(
                        Diagnostic::error(s.span(), "`return g(...)` can't come after the `yield`")
                            .with_note("`return g(...)` stands for the `yield`, and a lending function yields exactly once"),
                    );
                }
                Reach::NONE
            }
            v::Stmt::Return(_) | v::Stmt::Raise(_) => Reach::NONE,
            v::Stmt::If(i) => {
                let mut out = if i.else_body().is_none() {
                    r
                } else {
                    Reach::NONE
                };
                for b in i.branches() {
                    out = out.join(self.block(b.body(), r, banned));
                }
                if let Some(b) = i.else_body() {
                    out = out.join(self.block(b, r, banned));
                }
                out
            }
            v::Stmt::Match(m) => {
                let arms = cases(m);
                let mut out = if arms.is_empty() { r } else { Reach::NONE };
                for a in arms {
                    out = out.join(self.block(a.body(), r, banned));
                }
                out
            }
            v::Stmt::Try(t) => {
                let mut out = self.block(t.body(), r, Some("a `try` body"));
                for a in t.arms() {
                    out = out.join(self.block(a.body(), r, Some("an `except` arm")));
                }
                out
            }
            v::Stmt::With(w) => self.block(w.body(), r, Some("a `with` block")),
            v::Stmt::Let(l) => match l.except() {
                Some(ex) => r.join(self.block(ex.block(), r, Some("an `except` arm"))),
                None => r,
            },
            v::Stmt::Pass(_) | v::Stmt::ExprStmt(_) | v::Stmt::StmtError(_) => r,
        }
    }
}

impl Checker<'_> {
    /// Check that every path of the lending `def` yields exactly once, and
    /// note which statements run after the `yield`.
    pub(crate) fn lending_paths(&mut self, decl: v::DeclParts, body: v::Block) {
        let mut paths = Paths {
            diags: Vec::new(),
            cleanup: HashSet::new(),
            misplaced: false,
        };
        let end = paths.block(
            body,
            Reach {
                no: true,
                yes: false,
            },
            None,
        );
        if end.no && !paths.misplaced {
            let at = decl.lends().map_or(decl.name().span(), |l| l.span());
            paths.diags.push(
                Diagnostic::error(
                    at,
                    format!("`{}` can finish without a `yield`", decl.name().text()),
                )
                .with_primary_label("a lending function must `yield` exactly once")
                .with_note("every path that doesn't raise needs a `yield`; the code after it is the cleanup"),
            );
        }
        for d in paths.diags {
            self.err(d);
        }
        self.lend_cleanup = paths.cleanup;
    }

    /// `yield value` or `name = yield value`.
    pub(crate) fn yield_stmt(&mut self, target: Option<v::Target>, value: v::Expr, at: Span) {
        let (lends, ret) = match &self.func {
            Some(f) => (f.lends, f.ret.clone()),
            None => (None, Type::Error),
        };
        match lends {
            Some(true) => self.check(value, &ret, &Ctx::Yield),
            Some(false) => {
                self.synth(value);
            }
            None => {
                self.synth(value);
                self.err(
                    Diagnostic::error(at, "`yield` only works in a function declared `lends`")
                        .with_note(
                            "write `-> T lends` after the return type, as in `def f() -> T lends:`",
                        ),
                );
            }
        }
        if let Some(v::Target::Name(ident)) = target {
            let outcome = self.outcome_type();
            if let Some(&id) = self.typed.res.bindings.get(&ident.span()) {
                self.typed.local_types[id.0 as usize] = outcome;
            }
        }
    }

    /// The prelude's `Outcome`.
    fn outcome_type(&mut self) -> Type {
        let id = self
            .typed
            .res
            .prelude()
            .and_then(|m| self.typed.res.scopes.get(m)?.own.get("Outcome").copied());
        match id {
            Some(Item::Type(t)) => self.named_type(t),
            _ => Type::Error,
        }
    }

    /// A `return` in a lending function: only `return g(...)` for a `g`
    /// that lends the same type.
    pub(crate) fn lending_return(&mut self, span: Span, value: Option<v::Expr>) {
        let Some(f) = &self.func else { return };
        let (name, ret) = (f.name.clone(), f.ret.clone());
        let note = "a lending function gives its value with `yield`; its only `return` is `return g(...)`, where `g` lends the same type";
        let Some(e) = value else {
            self.err(
                Diagnostic::error(span, format!("`{name}` can't `return` here")).with_note(note),
            );
            return;
        };
        let inner = strip_parens(e);
        if !matches!(inner, v::Expr::Call(_)) {
            self.synth(e);
            self.err(
                Diagnostic::error(span, format!("`{name}` can't return a value")).with_note(note),
            );
            return;
        }
        self.lend_ok = Some(inner.span());
        let t = self.synth(e);
        self.lend_ok = None;
        if !self.typed.lent_calls.contains(&inner.span()) {
            if !t.is_error() {
                self.err(
                    Diagnostic::error(span, format!("`{name}` can't return a value"))
                        .with_primary_label("this call doesn't lend")
                        .with_note(note),
                );
            }
        } else if !t.is_error() && !ret.is_error() && t != ret {
            let callee = match inner {
                v::Expr::Call(c) => self.short(c.func(), "this function"),
                _ => String::new(),
            };
            self.err(
                Diagnostic::error(
                    e.span(),
                    format!("`{callee}` lends `{t}`, but `{name}` lends `{ret}`"),
                )
                .with_note("`return g(...)` passes the loan on, so both must lend the same type"),
            );
        }
    }

    /// A call of a lending callee must be the call of a `with`, or of a
    /// `return g(...)` in a lending function.
    pub(crate) fn check_plain_lend(&mut self, call: v::Expr, func: v::Expr) {
        let lent: Option<Type> = match self.typed.res.uses.get(&func.span()).copied() {
            Some(Res::Func(id)) => self.typed.sigs[id.0 as usize]
                .as_ref()
                .filter(|s| s.lends)
                .map(|s| s.ret.clone()),
            _ => match self.typed.expr_types.get(&func.span()) {
                Some(Type::Fn {
                    lends: true, ret, ..
                }) => Some((**ret).clone()),
                _ => None,
            },
        };
        let Some(t) = lent else { return };
        if self.lend_ok == Some(call.span()) {
            self.typed.lent_calls.insert(call.span());
            return;
        }
        let callee = self.short(func, "this function");
        let text = self.short(call, "f(...)");
        let var = match &t {
            Type::Named(_, n, _) => n.to_lowercase(),
            _ => "value".to_string(),
        };
        self.err(Diagnostic::error(
            call.span(),
            format!("`{callee}` lends a {t}; use `with {text} as {var}:`"),
        ));
    }

    /// `with f(x) as name:` block.
    pub(crate) fn with_stmt(&mut self, call: v::Expr, name: v::Target, body: v::Block) {
        let inner = strip_parens(call);
        let t = if let v::Expr::Call(c) = inner {
            let func = c.func();
            self.lend_ok = Some(inner.span());
            let t = self.synth(call);
            self.lend_ok = None;
            if !self.typed.lent_calls.contains(&inner.span()) && !t.is_error() {
                let f = self.short(func, "this function");
                self.err(
                    Diagnostic::error(
                        call.span(),
                        format!("`{f}` doesn't lend; `with` needs a `-> T lends` function"),
                    )
                    .with_note("write `with f(...) as name:` for a function declared `-> T lends`"),
                );
                Type::Error
            } else {
                t
            }
        } else {
            self.synth(call);
            self.err(
                Diagnostic::error(
                    call.span(),
                    "`with` needs a call to a `-> T lends` function",
                )
                .with_note("write `with f(...) as name:`"),
            );
            Type::Error
        };
        if let v::Target::Name(ident) = name {
            if let Some(&id) = self.typed.res.bindings.get(&ident.span()) {
                self.typed.local_types[id.0 as usize] = t;
            }
        }
        self.block(body);
    }

    /// Errors that would leave a lending function after its `yield`.
    pub(crate) fn cleanup_raises(&mut self, items: Vec<Raised>) {
        let mut seen: Vec<Span> = Vec::new();
        for it in &items {
            if seen.contains(&it.site) {
                continue;
            }
            seen.push(it.site);
            let tys: Vec<Type> = items
                .iter()
                .filter(|o| o.site == it.site)
                .map(|o| o.ty.clone())
                .collect();
            let list = self.ticks(&tys, "and");
            self.err(
                Diagnostic::error(it.site, "cleanup can't raise")
                    .with_primary_label(format!("this can raise {list}"))
                    .with_note("the borrower is already done, so the error has nowhere to go; handle it with `try`/`except`"),
            );
        }
    }
}
