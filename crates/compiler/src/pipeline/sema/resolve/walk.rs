//! The walk over statements and expressions.

use super::suggest::python_habit;
use super::*;

impl<'a> Resolver<'a> {
    /// A comprehension is a scope of its own. As in Python, the first
    /// iterable is evaluated outside it; each later clause and the element
    /// see the names bound before them.
    pub(super) fn comprehension(
        &mut self,
        elem: v::Expr<'a>,
        clauses: impl Iterator<Item = v::Clause<'a>>,
    ) {
        let mut opened = false;
        for c in clauses {
            match c {
                v::Clause::CompFor(f) => {
                    self.expr(f.iter());
                    if !opened {
                        self.scopes.push(Vec::new());
                        opened = true;
                    }
                    for n in f.target().names() {
                        self.bind_name(n, LocalKind::Comp);
                    }
                }
                v::Clause::CompIf(c) => self.expr(c.cond()),
            }
        }
        self.expr(elem);
        if opened {
            self.end_scope();
        }
    }

    pub(super) fn stmt(&mut self, stmt: v::Stmt<'a>) {
        match stmt {
            v::Stmt::Let(l) => {
                self.expr(l.value());
                if let Some(ex) = l.except() {
                    self.scopes.push(Vec::new());
                    if let Some(b) = ex.binding().filter(|b| b.text() != "_") {
                        self.bind_name(b, LocalKind::Let);
                    }
                    self.block(ex.block());
                    self.end_scope();
                }
                for n in l.target().names() {
                    self.bind_name(n, LocalKind::Let);
                }
            }
            v::Stmt::Yield(y) => {
                self.expr(y.value());
                if let Some(v::Target::Name(n)) = y.target() {
                    self.bind_name(n, LocalKind::Let);
                }
            }
            v::Stmt::With(w) => {
                self.expr(w.call());
                // The name and the block's bindings stay inside the block.
                self.scopes.push(Vec::new());
                if let v::Target::Name(n) = w.target() {
                    self.bind_name(n, LocalKind::Let);
                }
                self.block(w.body());
                self.end_scope();
            }
            v::Stmt::Return(r) => {
                if let Some(e) = r.value() {
                    self.expr(e);
                }
            }
            v::Stmt::Raise(r) => {
                if let Some(e) = r.value() {
                    self.expr(e);
                }
            }
            v::Stmt::Try(t) => {
                self.block(t.body());
                for arm in t.arms() {
                    self.scopes.push(Vec::new());
                    if let Some(p) = arm.pattern() {
                        self.bind_pattern(p, None);
                    }
                    let damaged = matches!(arm.pattern(), Some(v::Pattern::PError(_)));
                    self.damaged += u32::from(damaged);
                    if let Some(g) = arm.guard() {
                        self.expr(g);
                    }
                    self.block(arm.body());
                    self.damaged -= u32::from(damaged);
                    self.end_scope();
                }
            }
            v::Stmt::If(i) => {
                for b in i.branches() {
                    self.expr(b.cond());
                    let damaged = matches!(b.cond(), v::Expr::ErrorExpr(_));
                    self.damaged += u32::from(damaged);
                    self.block(b.body());
                    self.damaged -= u32::from(damaged);
                }
                if let Some(body) = i.else_body() {
                    self.block(body);
                }
            }
            v::Stmt::ExprStmt(e) => self.expr(e.expr()),
            v::Stmt::Match(m) => {
                self.expr(m.scrutinee());
                for arm in m.arms() {
                    // A hole arm only stands in a quote, which isn't walked.
                    let v::Arm::Case(arm) = arm else { continue };
                    self.scopes.push(Vec::new());
                    self.bind_pattern(arm.pattern(), None);
                    let damaged = matches!(arm.pattern(), v::Pattern::PError(_));
                    self.damaged += u32::from(damaged);
                    if let Some(g) = arm.guard() {
                        self.expr(g);
                    }
                    self.block(arm.body());
                    self.damaged -= u32::from(damaged);
                    self.end_scope();
                }
            }
            v::Stmt::Pass(_) | v::Stmt::StmtError(_) => {}
        }
    }

    /// Bind the names in `p`. `reuse`: the names the first alternative of an
    /// enclosing or-pattern bound; a later alternative binds the same
    /// locals instead of new ones.
    pub(super) fn bind_pattern(
        &mut self,
        p: v::Pattern<'a>,
        reuse: Option<&HashMap<String, LocalId>>,
    ) {
        match p {
            v::Pattern::PBind(b) => self.bind_pattern_name(b.name(), reuse),
            v::Pattern::PAs(a) => {
                self.bind_pattern(a.pattern(), reuse);
                self.bind_pattern_name(a.name(), reuse);
            }
            v::Pattern::PParen(inner) => self.bind_pattern(inner.inner(), reuse),
            v::Pattern::PCtor(c) => {
                for a in c.args().into_iter().flat_map(|a| a.items()) {
                    self.bind_pattern(a.pattern(), reuse);
                }
            }
            v::Pattern::PTuple(t) => {
                for item in t.items() {
                    self.bind_pattern(item, reuse);
                }
            }
            v::Pattern::PList(l) => {
                for item in l.items().items() {
                    self.bind_pattern(item, reuse);
                }
                if let Some(name) = l.rest().and_then(|r| r.name()) {
                    self.bind_pattern_name(name, reuse);
                }
            }
            v::Pattern::POr(o) => {
                let mut alts = o.alts();
                let Some(first) = alts.next() else {
                    return;
                };
                let mark = self.scopes.last().map_or(0, Vec::len);
                self.bind_pattern(first, reuse);
                let bound: HashMap<String, LocalId> = self
                    .scopes
                    .last()
                    .map(|s| s[mark..].iter().cloned().collect())
                    .unwrap_or_default();
                let mut all = bound.clone();
                if let Some(r) = reuse {
                    all.extend(r.iter().map(|(k, v)| (k.clone(), *v)));
                }
                for alt in alts {
                    self.bind_pattern(alt, Some(&all));
                }
            }
            v::Pattern::PWild(_)
            | v::Pattern::PLit(_)
            | v::Pattern::PNone(_)
            | v::Pattern::PError(_) => {}
        }
    }

    pub(super) fn bind_pattern_name(
        &mut self,
        name: v::Name,
        reuse: Option<&HashMap<String, LocalId>>,
    ) {
        if let Some(&id) = reuse.and_then(|r| r.get(name.text())) {
            self.res.bindings.insert(name.span(), id);
            return;
        }
        // A name the first alternative didn't bind is a new binding; the
        // checker reports the mismatch.
        self.bind_name(name, LocalKind::Pattern);
    }

    pub(super) fn expr(&mut self, e: v::Expr<'a>) {
        match e {
            v::Expr::Name(n) => {
                let (name, span) = (n.text(), n.span());
                let found = match crate::constructs::macros::resolve::home_module(
                    &self.res, span, self.cur,
                ) {
                    Some(m) => self.lookup_from(name, span, m),
                    None => self.lookup(name),
                };
                match found {
                    Some(res) => self.record_use(span, res),
                    None if self.tparam_names.iter().any(|t| t == name) => {}
                    None => self.unknown(name, span),
                }
            }
            v::Expr::Quote(q) => {
                for h in q.holes() {
                    self.expr(h.expr());
                }
            }
            v::Expr::Hole(_) => {}
            v::Expr::Call(c) => {
                self.expr(c.func());
                for a in c.args() {
                    self.expr(a.value());
                }
            }
            v::Expr::Attr(a) => {
                if !self.qualified(e) {
                    self.expr(a.base());
                }
            }
            v::Expr::Index(x) => {
                self.expr(x.base());
                self.expr(x.index());
            }
            v::Expr::Slice(x) => {
                self.expr(x.base());
                for b in x.lo().into_iter().chain(x.hi()) {
                    self.expr(b);
                }
            }
            v::Expr::Paren(p) => self.expr(p.inner()),
            v::Expr::Unary(u) => self.expr(u.operand()),
            v::Expr::Binary(b) => {
                self.expr(b.lhs());
                self.expr(b.rhs());
            }
            v::Expr::Cond(c) => {
                self.expr(c.then());
                self.expr(c.cond());
                self.expr(c.otherwise());
            }
            v::Expr::Fstr(f) => {
                for p in f.parts() {
                    if let v::FstrPart::FstrExpr(x) = p {
                        self.expr(x.expr());
                    }
                }
            }
            v::Expr::Spread(x) => self.expr(x.inner()),
            v::Expr::List(l) => l.items().for_each(|e| self.expr(e)),
            v::Expr::Tuple(t) => t.items().for_each(|e| self.expr(e)),
            v::Expr::Dict(d) => d.items().for_each(|e| self.expr(e)),
            v::Expr::Comp(c) => self.comprehension(c.elem(), c.clauses()),
            v::Expr::DictComp(c) => self.comprehension(c.elem(), c.clauses()),
            v::Expr::Lambda(l) => {
                self.scopes.push(Vec::new());
                // A lambda's parameter that repeats an enclosing one is a
                // rebinding, not a duplicate parameter.
                self.lambda_params = true;
                for p in l.params().items() {
                    let name = p.name();
                    if name != "_" {
                        self.bind(&name, p.name_span(), LocalKind::Param);
                    }
                }
                self.lambda_params = false;
                self.expr(l.body());
                self.end_scope();
            }
            v::Expr::Int(_)
            | v::Expr::Float(_)
            | v::Expr::Str(_)
            | v::Expr::Bool(_)
            | v::Expr::NoneLit(_)
            | v::Expr::ErrorExpr(_) => {}
        }
    }

    pub(super) fn record_use(&mut self, span: Span, res: Res) {
        self.res.uses.insert(span, res);
        if let Res::Func(f) | Res::Value(f) = res {
            self.res.edges.push((self.func, f, span));
        }
    }

    /// Report each top-level value that depends on itself, directly or
    /// through functions and other values.
    pub(super) fn value_cycles(&mut self) {
        let tree = self.tree;
        let value = |f: FuncId| {
            let d = v::DeclParts(self.res.func_node(tree, f));
            (d.kind() == Kind::Value).then(|| (d.name_text(), d.name_span()))
        };
        let name = |f: FuncId| v::DeclParts(self.res.func_node(tree, f)).name_text();
        let d = value_cycle_diagnostics(&self.res, value, name, &self.res.edges, &[]);
        self.diags.extend(d);
    }

    /// `a.b.name` where `a.b` is an imported module: resolve `name` in it.
    /// Returns whether `e` was handled (so the caller must not resolve its
    /// base as a value).
    pub(super) fn qualified(&mut self, e: v::Expr<'a>) -> bool {
        let span = e.span();
        let mut parts: Vec<(&str, Span)> = Vec::new();
        let mut cur = e;
        loop {
            match cur {
                v::Expr::Attr(a) => {
                    parts.push((a.name().text(), a.name().span()));
                    cur = a.base();
                }
                v::Expr::Name(n) => {
                    parts.push((n.text(), n.span()));
                    break;
                }
                _ => return false,
            }
        }
        parts.reverse();
        let root = parts[0].0;
        if self.lookup_local(root).is_some() || self.res.item_named(self.cur, root).is_some() {
            return false;
        }
        let whole = span;
        let imports = self.res.scopes[self.cur].mod_imports.clone();
        let names: Vec<&str> = parts.iter().map(|p| p.0).collect();
        if let [module, member] = names[..] {
            if self.res.scopes[self.cur]
                .builtin_modules
                .iter()
                .any(|b| b == module)
            {
                match Builtin::in_module(module, member) {
                    Some(b) => self.record_use(span, Res::Builtin(b)),
                    None => {
                        self.res.unknown.push(span);
                        let mut d = Diagnostic::error(
                            parts[1].1,
                            format!("module `{module}` has no name `{member}`"),
                        );
                        let all = ["full_match", "host_definition", "host_fresh"];
                        if let Some(s) = did_you_mean(member, all) {
                            d = d.with_note(format!("did you mean `{s}`?"));
                        }
                        self.diags.push(d);
                    }
                }
                return true;
            }
        }
        // `a.b.name` with `a.b` a module.
        let found = imports
            .iter()
            .find(|(p, _)| p.len() + 1 == names.len() && p.iter().zip(&names).all(|(a, b)| a == b));
        if let Some(&(_, target)) = found {
            let (member, span) = parts[parts.len() - 1];
            let module_name = self.res.modules[target].name.clone();
            match self.res.scopes[target].own.get(member).copied() {
                None => {
                    self.res.unknown.push(span);
                    let mut d = Diagnostic::error(
                        span,
                        format!("module `{module_name}` has no name `{member}`"),
                    );
                    let own = self.res.scopes[target].own.keys().map(String::as_str);
                    if let Some(s) = did_you_mean(member, own) {
                        d = d.with_note(format!("did you mean `{s}`?"));
                    }
                    self.diags.push(d);
                }
                Some(item) => {
                    let decl = self.item_decl(item);
                    if let Some(private) = decl.private().map(|p| p.span()) {
                        self.res.unknown.push(span);
                        self.diags.push(
                            Diagnostic::error(
                                span,
                                format!("`{member}` is private to module `{module_name}`"),
                            )
                            .with_label(private, format!("`{member}` is declared `private` here"))
                            .with_note(
                                "a `private` name can only be used in the file that declares it",
                            ),
                        );
                    } else {
                        self.record_use(span, item.res());
                        if matches!(item.res(), Res::Func(_) | Res::Value(_)) {
                            self.record_use(whole, item.res());
                        }
                    }
                }
            }
            return true;
        }
        // `a.b` where `a.b` is itself a module (or `a` alone is a prefix).
        if imports
            .iter()
            .any(|(p, _)| p.len() >= names.len() && p.iter().zip(&names).all(|(a, b)| a == b))
        {
            self.res.unknown.push(span);
            self.diags.push(
                Diagnostic::error(
                    span,
                    format!("`{}` is a module, not a value", names.join(".")),
                )
                .with_note(format!(
                    "use a name from it, as in `{}.name`",
                    names.join(".")
                )),
            );
            return true;
        }
        false
    }

    pub(super) fn is_module_root(&self, name: &str) -> bool {
        self.res.scopes[self.cur]
            .mod_imports
            .iter()
            .any(|(p, _)| p[0] == name)
            || self.res.scopes[self.cur]
                .builtin_modules
                .iter()
                .any(|b| b == name)
    }

    pub(super) fn unknown(&mut self, name: &str, span: Span) {
        self.res.unknown.push(span);
        if self.damaged > 0 || self.res.scopes[self.cur].poisoned.contains(name) {
            return;
        }
        if self.is_module_root(name) {
            self.diags.push(
                Diagnostic::error(span, format!("`{name}` is a module, not a value"))
                    .with_note(format!("use a name from it, as in `{name}.name`")),
            );
            return;
        }
        let mut d = Diagnostic::error(span, format!("unknown name `{name}`"));
        let math = matches!(name, "exp" | "log").then_some("math");
        let removed = match name {
            "Ok" => Some("return the value itself: `return x`"),
            "Err" => Some("raise the error: `raise e`"),
            _ => None,
        };
        let variants: Vec<&str> = self
            .tree
            .iter()
            .filter(|d| d.kind == Kind::Enum)
            .filter(|d| removed.is_none() || d.span.file != crate::driver::source::CORE_FILE)
            .map(v::DeclParts)
            .filter(|d| d.variants().items().any(|x| x.name().text() == name))
            .map(|d| d.name().text())
            .collect();
        if let (Some(module), true) = (math, variants.is_empty()) {
            d = d.with_note(format!(
                "`{name}` is in the `{module}` module; add `from {module} import {name}` at the top"
            ));
        } else if let [enum_name] = variants.as_slice() {
            d = d.with_note(format!(
                "`{name}` is a case of the enum `{enum_name}`; write `{enum_name}.{name}`"
            ));
        } else if let (Some(note), true) = (removed, variants.is_empty()) {
            d = Diagnostic::error(span, format!("`{name}` doesn't exist in Ouro")).with_note(note);
        } else if let Some(&(_, bound, kind)) = self.expired.iter().rev().find(|(n, ..)| n == name)
        {
            // Checked before `python_habit`: a name the user did bind (now
            // out of scope) isn't a reach for Python's built-in.
            d = if kind == LocalKind::Comp {
                d.with_label(
                    bound,
                    format!("`{name}` is bound here, inside a comprehension"),
                )
                .with_note("a comprehension's `for` names are visible only inside its `[...]`")
            } else {
                d.with_label(bound, format!("`{name}` is bound here, inside a block"))
                    .with_note("a name bound inside a block (such as an `if` branch) isn't visible after the block ends")
            };
        } else if let Some(note) = python_habit(name) {
            d = d.with_note(note);
        } else if let Some(s) = self.suggest(name) {
            d = d.with_note(format!("did you mean `{s}`?"));
        }
        self.diags.push(d);
    }

    pub(super) fn suggest(&self, name: &str) -> Option<String> {
        let mut candidates: Vec<&str> = self
            .scopes
            .iter()
            .flatten()
            .map(|(n, _)| n.as_str())
            .collect();
        let scope = &self.res.scopes[self.cur];
        candidates.extend(scope.own.keys().map(String::as_str));
        candidates.extend(scope.imported.keys().map(String::as_str));
        candidates.extend(scope.builtin_imported.keys().map(String::as_str));
        candidates.extend(Builtin::ALL.iter().map(|b| b.name()));
        candidates.extend(["True", "False", "None"]);
        did_you_mean(name, candidates)
    }
}
