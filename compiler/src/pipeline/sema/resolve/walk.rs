//! The walk over statements and expressions.

use super::suggest::python_habit;
use super::*;

impl<'a> Resolver<'a> {
    /// A comprehension is a scope of its own. As in Python, the first
    /// iterable is evaluated outside it; each later clause and the element
    /// see the names bound before them.
    pub(super) fn comprehension(&mut self, elem: &Expr, clauses: &[CompClause]) {
        let mut opened = false;
        for c in clauses {
            match c {
                CompClause::For { target, iter, .. } => {
                    self.expr(iter);
                    if !opened {
                        self.scopes.push(Vec::new());
                        opened = true;
                    }
                    for ident in target.idents() {
                        self.bind(ident, LocalKind::Comp);
                    }
                }
                CompClause::If { cond, .. } => self.expr(cond),
            }
        }
        self.expr(elem);
        if opened {
            self.end_scope();
        }
    }

    pub(super) fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                target,
                value,
                except,
                ..
            } => {
                self.expr(value);
                if let Some(ex) = except {
                    self.scopes.push(Vec::new());
                    if let Some(b) = ex.binding.as_ref().filter(|b| b.name != "_") {
                        self.bind(b, LocalKind::Let);
                    }
                    self.block(&ex.block);
                    self.end_scope();
                }
                for ident in target.idents() {
                    self.bind(ident, LocalKind::Let);
                }
            }
            StmtKind::Yield { target, value, .. } => {
                self.expr(value);
                if let Some(BindTarget::Name(ident)) = target {
                    self.bind(ident, LocalKind::Let);
                }
            }
            StmtKind::With {
                call, name, body, ..
            } => {
                self.expr(call);
                // The name and the block's bindings stay inside the block.
                self.scopes.push(Vec::new());
                if let BindTarget::Name(ident) = name {
                    self.bind(ident, LocalKind::Let);
                }
                self.block(body);
                self.end_scope();
            }
            StmtKind::Return(value) | StmtKind::Raise(value) => {
                if let Some(e) = value {
                    self.expr(e);
                }
            }
            StmtKind::Try { body, arms, .. } => {
                self.block(body);
                for arm in arms {
                    self.scopes.push(Vec::new());
                    if let Some(p) = &arm.pattern {
                        self.bind_pattern(p, None);
                    }
                    let damaged = matches!(
                        arm.pattern.as_ref().map(|p| &p.kind),
                        Some(PatternKind::Error)
                    );
                    self.damaged += u32::from(damaged);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    self.block(&arm.body);
                    self.damaged -= u32::from(damaged);
                    self.end_scope();
                }
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                for b in branches {
                    self.expr(&b.cond);
                    let damaged = matches!(b.cond.kind, ExprKind::Error);
                    self.damaged += u32::from(damaged);
                    self.block(&b.body);
                    self.damaged -= u32::from(damaged);
                }
                if let Some(body) = else_body {
                    self.block(body);
                }
            }
            StmtKind::Expr(e) => self.expr(e),
            StmtKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.scopes.push(Vec::new());
                    self.bind_pattern(&arm.pattern, None);
                    let damaged = matches!(arm.pattern.kind, PatternKind::Error);
                    self.damaged += u32::from(damaged);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    self.block(&arm.body);
                    self.damaged -= u32::from(damaged);
                    self.end_scope();
                }
            }
            StmtKind::Pass | StmtKind::Error => {}
        }
    }

    /// Bind the names in `p`. `reuse`: the names the first alternative of an
    /// enclosing or-pattern bound; a later alternative binds the same
    /// locals instead of new ones.
    pub(super) fn bind_pattern(&mut self, p: &Pattern, reuse: Option<&HashMap<String, LocalId>>) {
        match &p.kind {
            PatternKind::Binding(ident) => self.bind_pattern_name(ident, reuse),
            PatternKind::As { pat, name } => {
                self.bind_pattern(pat, reuse);
                self.bind_pattern_name(name, reuse);
            }
            PatternKind::Paren(inner) => self.bind_pattern(inner, reuse),
            PatternKind::Ctor { args, .. } => {
                for a in args.iter().flatten() {
                    self.bind_pattern(&a.pat, reuse);
                }
            }
            PatternKind::Tuple(items) => {
                for item in items {
                    self.bind_pattern(item, reuse);
                }
            }
            PatternKind::List { items, rest } => {
                for item in items {
                    self.bind_pattern(item, reuse);
                }
                if let Some(Some(name)) = rest.as_ref().map(|r| r.name.as_ref()) {
                    self.bind_pattern_name(name, reuse);
                }
            }
            PatternKind::Or(alts) => {
                let Some((first, rest)) = alts.split_first() else {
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
                for alt in rest {
                    self.bind_pattern(alt, Some(&all));
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::None
            | PatternKind::Error => {}
        }
    }

    pub(super) fn bind_pattern_name(
        &mut self,
        ident: &Ident,
        reuse: Option<&HashMap<String, LocalId>>,
    ) {
        if let Some(&id) = reuse.and_then(|r| r.get(&ident.name)) {
            self.res.bindings.insert(ident.span, id);
            return;
        }
        // A name the first alternative didn't bind is a new binding; the
        // checker reports the mismatch.
        self.bind(ident, LocalKind::Pattern);
    }

    pub(super) fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Name(name) => {
                let found = match crate::constructs::macros::resolve::home_module(
                    &self.res, e.span, self.cur,
                ) {
                    Some(m) => self.lookup_from(name, e.span, m),
                    None => self.lookup(name),
                };
                match found {
                    Some(res) => self.record_use(e.span, res),
                    None if self.tparam_names.contains(name) => {}
                    None => self.unknown(name, e.span),
                }
            }
            ExprKind::Quote(q) => {
                for h in &q.holes {
                    self.expr(&h.expr);
                }
            }
            ExprKind::Hole(_) => {}
            ExprKind::Call { func, args } => {
                self.expr(func);
                for a in args {
                    self.expr(&a.value);
                }
            }
            ExprKind::Field { base, .. } => {
                if !self.qualified(e) {
                    self.expr(base);
                }
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Slice { base, lo, hi } => {
                self.expr(base);
                for x in lo.iter().chain(hi) {
                    self.expr(x);
                }
            }
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                self.expr(then);
                self.expr(cond);
                self.expr(otherwise);
            }
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(e, _) = p {
                        self.expr(e);
                    }
                }
            }
            ExprKind::Spread(x) => self.expr(x),
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for e in items {
                    self.expr(e);
                }
            }
            ExprKind::Comprehension { elem, clauses } => self.comprehension(elem, clauses),
            ExprKind::Lambda(l) => {
                self.scopes.push(Vec::new());
                // A lambda's parameter that repeats an enclosing one is a
                // rebinding, not a duplicate parameter.
                self.lambda_params = true;
                for p in &l.params {
                    if p.name.name != "_" {
                        self.bind(&p.name, LocalKind::Param);
                    }
                }
                self.lambda_params = false;
                self.expr(&l.body);
                self.end_scope();
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::None
            | ExprKind::Error => {}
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
        let d = value_cycle_diagnostics(&self.res, self.module, &self.res.edges, &[]);
        self.diags.extend(d);
    }

    /// `a.b.name` where `a.b` is an imported module: resolve `name` in it.
    /// Returns whether `e` was handled (so the caller must not resolve its
    /// base as a value).
    pub(super) fn qualified(&mut self, e: &Expr) -> bool {
        let mut parts: Vec<(&str, Span)> = Vec::new();
        let mut cur = e;
        loop {
            match &cur.kind {
                ExprKind::Field { base, name } => {
                    parts.push((&name.name, name.span));
                    cur = base;
                }
                ExprKind::Name(n) => {
                    parts.push((n, cur.span));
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
        let imports = self.res.scopes[self.cur].mod_imports.clone();
        let names: Vec<&str> = parts.iter().map(|p| p.0).collect();
        if let [module, member] = names[..] {
            if self.res.scopes[self.cur]
                .builtin_modules
                .iter()
                .any(|b| b == module)
            {
                match Builtin::in_module(module, member) {
                    Some(b) => self.record_use(e.span, Res::Builtin(b)),
                    None => {
                        self.res.unknown.push(e.span);
                        let mut d = Diagnostic::error(
                            parts[1].1,
                            format!("module `{module}` has no name `{member}`"),
                        );
                        let all = Builtin::MATH.iter().map(|b| b.name());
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
                    self.res.unknown.push(e.span);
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
                    if let Some(private) = decl.private {
                        self.res.unknown.push(e.span);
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
                        self.record_use(e.span, item.res());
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
            self.res.unknown.push(e.span);
            self.diags.push(
                Diagnostic::error(
                    e.span,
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
        let math = [MATH_MODULE]
            .into_iter()
            .find(|m| Builtin::in_module(m, name).is_some());
        let removed = match name {
            "Ok" => Some("return the value itself: `return x`"),
            "Err" => Some("raise the error: `raise e`"),
            _ => None,
        };
        let variants: Vec<&str> = self
            .module
            .decls
            .iter()
            .filter(|d| d.head == DeclHead::Enum)
            .filter(|d| removed.is_none() || d.span.file != crate::driver::source::PRELUDE_FILE)
            .filter(|d| d.variants.iter().any(|v| v.name.name == name))
            .map(|d| d.name.name.as_str())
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
        candidates.extend(
            Builtin::ALL
                .iter()
                .filter(|b| **b != Builtin::RustCall)
                .map(|b| b.name()),
        );
        candidates.extend(["True", "False", "None"]);
        did_you_mean(name, candidates)
    }
}
