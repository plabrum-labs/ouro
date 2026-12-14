//! Scope stack, bindings and name lookup.

use super::*;

/// The names of a declaration's type parameters.
fn tparam_names<'a>(d: v::DeclParts<'a>) -> impl Iterator<Item = String> + 'a {
    let ps = (d.kind() != Kind::Hole).then(|| d.tparams());
    ps.into_iter()
        .flat_map(|t| t.items())
        .map(|p| p.name().text().to_string())
}

impl<'a> Resolver<'a> {
    pub(super) fn decl(&mut self, node: &'a Node) {
        let decl = v::DeclParts(node);
        self.scopes.push(Vec::new());
        self.expired.clear();
        self.self_contract = self.res.func_locs[self.func.0 as usize]
            .owner
            .filter(|&o| self.res.type_node(self.tree, o).kind == Kind::Contract);
        let owner = self.res.func_locs[self.func.0 as usize].owner;
        self.tparam_names = tparam_names(decl)
            .chain(
                owner
                    .into_iter()
                    .flat_map(|o| tparam_names(v::DeclParts(self.res.type_node(self.tree, o)))),
            )
            .collect();
        if node.kind == Kind::Hole {
            self.scopes.clear();
            return;
        }
        // A form's setting is evaluated with the parameters before it in
        // scope, and is not a name of its own.
        let form = node.kind == Kind::Use;
        if !form {
            for default in decl.param_items().filter_map(|p| p.default()) {
                self.expr(default);
            }
        }
        for param in decl.param_items() {
            match param.default() {
                Some(default) if form => self.expr(default),
                _ => self.bind(&param.name(), param.name_span(), LocalKind::Param),
            }
        }
        if let Some(body) = decl.body() {
            self.block(body);
        }
        if let Some(init) = decl.init() {
            self.expr(init);
        }
        self.scopes.clear();
    }

    /// The defaults of a record's fields, resolved where they are written.
    pub(super) fn field_defaults(&mut self, node: &'a Node) {
        let decl = v::DeclParts(node);
        self.scopes.push(Vec::new());
        self.expired.clear();
        self.self_contract = None;
        self.tparam_names = tparam_names(decl).collect();
        for member in decl.members().items() {
            if let v::Member::Field(f) = member {
                if let Some(default) = f.default() {
                    self.expr(default);
                }
            }
        }
        self.scopes.clear();
    }

    pub(super) fn lookup_local(&self, name: &str) -> Option<LocalId> {
        self.scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev())
            .find(|(n, _)| n == name)
            .map(|&(_, id)| id)
    }

    pub(super) fn lookup(&self, name: &str) -> Option<Res> {
        if let Some(id) = self.lookup_local(name) {
            return Some(Res::Local(id));
        }
        self.lookup_outer(name)
    }

    /// `name` at `span`, written in module `m`'s code and put here.
    pub(super) fn lookup_from(&mut self, name: &str, span: Span, m: usize) -> Option<Res> {
        if let Some(id) = self.lookup_local(name) {
            if crate::constructs::macros::resolve::sees_local(&self.res, id, span) {
                return Some(Res::Local(id));
            }
        }
        let cur = std::mem::replace(&mut self.cur, m);
        let found = self.lookup_outer(name);
        self.cur = cur;
        found
    }

    fn lookup_outer(&self, name: &str) -> Option<Res> {
        if name == "Self" {
            if let Some(c) = self.self_contract {
                return Some(Res::Type(c));
            }
        }
        if let Some(item) = self.res.item_named(self.cur, name) {
            return Some(item.res());
        }
        if let Some(&b) = self.res.scopes[self.cur].builtin_imported.get(name) {
            return Some(Res::Builtin(b));
        }
        if let Some(b) = Builtin::from_name(name) {
            return Some(Res::Builtin(b));
        }
        None
    }

    /// Bind `name` in the innermost scope, reporting it if the name is
    /// already visible. The new binding is used from here on either way.
    pub(super) fn bind(&mut self, name: &str, span: Span, kind: LocalKind) {
        if let Some(existing) = self.lookup(name) {
            self.report_rebind(name, span, kind, existing);
        } else if self.is_module_root(name) {
            self.diags.push(
                Diagnostic::error(span, format!("`{name}` is already defined as a module"))
                    .with_note(REBIND_NOTE),
            );
        }
        let id = LocalId(self.res.locals.len() as u32);
        self.res.locals.push(Local {
            name: name.to_string(),
            span,
            kind,
            func: self.func,
        });
        self.res.bindings.insert(span, id);
        self.scopes
            .last_mut()
            .expect("a scope is open")
            .push((name.to_string(), id));
    }

    pub(super) fn bind_name(&mut self, n: v::Name, kind: LocalKind) {
        self.bind(n.text(), n.span(), kind);
    }

    pub(super) fn report_rebind(&mut self, name: &str, at: Span, kind: LocalKind, existing: Res) {
        let d = match existing {
            Res::Local(id) => {
                let earlier = self.res.local(id);
                if kind == LocalKind::Param
                    && earlier.kind == LocalKind::Param
                    && !self.lambda_params
                {
                    Diagnostic::error(at, format!("duplicate parameter `{name}`"))
                        .with_label(earlier.span, "first declared here")
                } else {
                    let label = match earlier.kind {
                        LocalKind::Param => format!("`{name}` is a parameter here"),
                        LocalKind::Let | LocalKind::Pattern | LocalKind::Comp => {
                            format!("`{name}` was bound here")
                        }
                    };
                    Diagnostic::error(at, format!("`{name}` is already bound"))
                        .with_primary_label(format!("can't bind `{name}` again"))
                        .with_label(earlier.span, label)
                        .with_note(REBIND_NOTE)
                }
            }
            Res::Type(t) => {
                let decl = v::DeclParts(self.res.type_node(self.tree, t));
                Diagnostic::error(
                    at,
                    format!(
                        "`{name}` is already defined as a {}",
                        type_kind(decl.kind())
                    ),
                )
                .with_label(decl.name_span(), format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Value(f) => {
                let span = v::DeclParts(self.res.func_node(self.tree, f)).name_span();
                Diagnostic::error(
                    at,
                    format!("`{name}` is already defined as a top-level value"),
                )
                .with_label(span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Func(f) => {
                let span = v::DeclParts(self.res.func_node(self.tree, f)).name_span();
                Diagnostic::error(at, format!("`{name}` is already defined as a function"))
                    .with_label(span, format!("`{name}` is defined here"))
                    .with_note(REBIND_NOTE)
            }
            Res::Builtin(b) => {
                Diagnostic::error(at, format!("`{name}` is already defined as a {}", b.kind()))
                    .with_note(REBIND_NOTE)
            }
            Res::Ctor(..) => {
                Diagnostic::error(at, format!("`{name}` is already defined as an enum case"))
                    .with_note(REBIND_NOTE)
            }
        };
        self.diags.push(d);
    }

    pub(super) fn block(&mut self, block: v::Block<'a>) {
        self.scopes.push(Vec::new());
        for stmt in block.stmts() {
            self.stmt(stmt);
        }
        self.end_scope();
    }

    /// Close the innermost scope, remembering its names for the hint.
    pub(super) fn end_scope(&mut self) {
        let scope = self.scopes.pop().expect("an open scope");
        for (name, id) in scope {
            let local = self.res.local(id);
            self.expired.push((name, local.span, local.kind));
        }
    }
}
