//! Scope stack, bindings and name lookup.

use super::*;

impl<'a> Resolver<'a> {
    pub(super) fn decl(&mut self, decl: &Decl) {
        self.scopes.push(Vec::new());
        self.expired.clear();
        self.self_contract = self.res.func_locs[self.func.0 as usize]
            .owner
            .filter(|&o| self.res.type_decl(self.module, o).head == DeclHead::Contract);
        let owner = self.res.func_locs[self.func.0 as usize].owner;
        self.tparam_names = decl
            .type_params
            .iter()
            .chain(
                owner
                    .iter()
                    .flat_map(|&o| &self.res.type_decl(self.module, o).type_params),
            )
            .map(|p| p.name.name.clone())
            .collect();
        // A form's setting is evaluated with the parameters before it in
        // scope, and is not a name of its own.
        let form = decl.head == DeclHead::Form;
        if !form {
            for default in decl
                .params
                .iter()
                .flatten()
                .filter_map(|p| p.default.as_ref())
            {
                self.expr(default);
            }
        }
        for param in decl.params.iter().flatten() {
            match &param.default {
                Some(default) if form => self.expr(default),
                _ => self.bind(&param.name, LocalKind::Param),
            }
        }
        // A model's field defaults are expressions run when a row is added.
        if crate::constructs::orm::resolve::is_model(decl) {
            for member in &decl.members {
                if let Member::Field(f) = member {
                    if let Some(default) = &f.default {
                        self.expr(default);
                    }
                }
            }
        }
        if let Some(body) = &decl.body {
            self.block(body);
        }
        if let Some(init) = &decl.init {
            self.expr(init);
        }
        self.scopes.clear();
    }

    /// The defaults of a record's fields, resolved where they are written.
    pub(super) fn field_defaults(&mut self, decl: &Decl) {
        self.scopes.push(Vec::new());
        self.expired.clear();
        self.self_contract = None;
        self.tparam_names = decl
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        for member in &decl.members {
            if let Member::Field(f) = member {
                if let Some(default) = &f.default {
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

    /// Bind `ident` in the innermost scope, reporting it if the name is
    /// already visible. The new binding is used from here on either way.
    pub(super) fn bind(&mut self, ident: &Ident, kind: LocalKind) {
        if let Some(existing) = self.lookup(&ident.name) {
            self.report_rebind(ident, kind, existing);
        } else if self.is_module_root(&ident.name) {
            self.diags.push(
                Diagnostic::error(
                    ident.span,
                    format!("`{}` is already defined as a module", ident.name),
                )
                .with_note(REBIND_NOTE),
            );
        }
        let id = LocalId(self.res.locals.len() as u32);
        self.res.locals.push(Local {
            name: ident.name.clone(),
            span: ident.span,
            kind,
            func: self.func,
        });
        self.res.bindings.insert(ident.span, id);
        self.scopes
            .last_mut()
            .expect("a scope is open")
            .push((ident.name.clone(), id));
    }

    pub(super) fn report_rebind(&mut self, ident: &Ident, kind: LocalKind, existing: Res) {
        let name = &ident.name;
        let d = match existing {
            Res::Local(id) => {
                let earlier = self.res.local(id);
                if kind == LocalKind::Param
                    && earlier.kind == LocalKind::Param
                    && !self.lambda_params
                {
                    Diagnostic::error(ident.span, format!("duplicate parameter `{name}`"))
                        .with_label(earlier.span, "first declared here")
                } else {
                    let label = match earlier.kind {
                        LocalKind::Param => format!("`{name}` is a parameter here"),
                        LocalKind::Let | LocalKind::Pattern | LocalKind::Comp => {
                            format!("`{name}` was bound here")
                        }
                    };
                    Diagnostic::error(ident.span, format!("`{name}` is already bound"))
                        .with_primary_label(format!("can't bind `{name}` again"))
                        .with_label(earlier.span, label)
                        .with_note(REBIND_NOTE)
                }
            }
            Res::Type(t) => {
                let decl = self.res.type_decl(self.module, t);
                Diagnostic::error(
                    ident.span,
                    format!("`{name}` is already defined as a {}", type_kind(decl.head)),
                )
                .with_label(decl.name.span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Value(f) => {
                let span = self.res.func_decl(self.module, f).name.span;
                Diagnostic::error(
                    ident.span,
                    format!("`{name}` is already defined as a top-level value"),
                )
                .with_label(span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Func(f) => {
                let span = self.res.func_decl(self.module, f).name.span;
                Diagnostic::error(
                    ident.span,
                    format!("`{name}` is already defined as a function"),
                )
                .with_label(span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Builtin(b) => Diagnostic::error(
                ident.span,
                format!("`{name}` is already defined as a {}", b.kind()),
            )
            .with_note(REBIND_NOTE),
            Res::Ctor(..) => Diagnostic::error(
                ident.span,
                format!("`{name}` is already defined as an enum case"),
            )
            .with_note(REBIND_NOTE),
        };
        self.diags.push(d);
    }

    pub(super) fn block(&mut self, block: &Block) {
        self.scopes.push(Vec::new());
        for stmt in &block.stmts {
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
