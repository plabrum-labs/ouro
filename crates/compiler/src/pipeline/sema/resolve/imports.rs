//! Import resolution.

use super::*;
use crate::driver::source::Unnamed;

fn unnamed_import(name: &Ident, module: &str, u: &Unnamed) -> Diagnostic {
    let n = &name.name;
    let d = Diagnostic::error(
        name.span,
        format!(
            "`{n}` of module `{module}` is a `{}`, which has no name to import",
            u.word
        ),
    );
    if u.on {
        return d;
    }
    d.with_note(format!(
        "`import {module}` and write `{module}.{n}`, as in `dependencies=[{module}.{n}]`"
    ))
}

impl<'a> Resolver<'a> {
    /// Bring in the names of module `m`'s imports.
    pub(super) fn imports(&mut self, m: usize) {
        let program = self.program;
        // `Json` is in scope inside the shipped `json` module itself.
        if self.is_library(m, "json") {
            if let Some(&Item::Type(error)) = self.res.scopes[m].own.get("ValidationError") {
                self.res.scopes[m].json = Some(error);
                if let Some(&Item::Type(n)) = self.res.scopes[m].own.get("Names") {
                    self.res.scopes[m].json_names = Some(n);
                }
            }
        }
        for linked in &program.modules[m].imports {
            let Some(target) = linked.target else {
                if self.builtin_import(m, &linked.import) {
                    continue;
                }
                match &linked.import.kind {
                    ImportKind::From { names, .. } => self.res.scopes[m]
                        .poisoned
                        .extend(names.iter().map(|n| n.name.clone())),
                    ImportKind::Module(path) => {
                        self.res.scopes[m]
                            .poisoned
                            .insert(path.parts[0].name.clone());
                    }
                }
                continue;
            };
            match &linked.import.kind {
                ImportKind::Module(path) => {
                    let parts: Vec<String> = path.parts.iter().map(|p| p.name.clone()).collect();
                    let root = &path.parts[0];
                    self.check_import_name(m, root, None);
                    self.res.scopes[m].mod_imports.push((parts, target));
                }
                ImportKind::From { path, names } => {
                    let target_name = path.dotted();
                    for name in names {
                        if name.name == "collect" && self.is_library(target, "macros") {
                            if self.check_import_name(m, name, None) {
                                self.res.scopes[m]
                                    .builtin_imported
                                    .insert(name.name.clone(), Builtin::Collect);
                            }
                            continue;
                        }
                        // `from checks import Checked`: the built-in contract,
                        // only from the shipped `checks` module.
                        if name.name == "Checked" && self.is_library(target, "checks") {
                            if let Some(&Item::Type(invalid)) =
                                self.res.scopes[target].own.get("Invalid")
                            {
                                if self.check_import_name(m, name, None) {
                                    self.res.scopes[m].checked = Some(invalid);
                                }
                                continue;
                            }
                        }
                        let Some(&item) = self.res.scopes[target].own.get(&name.name) else {
                            self.res.scopes[m].poisoned.insert(name.name.clone());
                            if let Some(u) = program.unnamed.get(&(target, name.name.clone())) {
                                if !u.failed {
                                    self.diags.push(unnamed_import(name, &target_name, u));
                                }
                                continue;
                            }
                            let mut d = Diagnostic::error(
                                name.span,
                                format!("module `{target_name}` has no name `{}`", name.name),
                            );
                            let own = self.res.scopes[target].own.keys().map(String::as_str);
                            if let Some(s) = did_you_mean(&name.name, own) {
                                d = d.with_note(format!("did you mean `{s}`?"));
                            }
                            self.diags.push(d);
                            continue;
                        };
                        let decl = self.item_decl(item);
                        if let Some(private) = decl.private().map(|p| p.span()) {
                            self.diags.push(
                                Diagnostic::error(
                                    name.span,
                                    format!("`{}` is private to module `{target_name}`", name.name),
                                )
                                .with_label(private, format!("`{}` is declared `private` here", name.name))
                                .with_note("a `private` name can only be used in the file that declares it"),
                            );
                            self.res.scopes[m].poisoned.insert(name.name.clone());
                            continue;
                        }
                        if self.check_import_name(m, name, Some(item)) {
                            self.res.scopes[m].imported.insert(name.name.clone(), item);
                        }
                    }
                }
            }
        }
    }

    /// An import of an internal module: bring its names in. Returns
    /// whether the import named one.
    pub(super) fn builtin_import(&mut self, m: usize, import: &Import) -> bool {
        let (ImportKind::Module(path) | ImportKind::From { path, .. }) = &import.kind;
        let dotted = path.dotted();
        // `ouro_macros` is internal: only library modules can import it.
        if !(dotted == MACROS_HOST && self.program.modules[m].library) {
            return false;
        }
        match &import.kind {
            ImportKind::Module(path) => {
                self.check_import_name(m, &path.parts[0], None);
                self.res.scopes[m].builtin_modules.push(dotted);
            }
            ImportKind::From { names, .. } => {
                for name in names {
                    let Some(b) = Builtin::in_module(&dotted, &name.name) else {
                        let mut d = Diagnostic::error(
                            name.span,
                            format!("module `{dotted}` has no name `{}`", name.name),
                        );
                        if let Some(s) =
                            did_you_mean(&name.name, vec!["host_definition", "host_fresh"])
                        {
                            d = d.with_note(format!("did you mean `{s}`?"));
                        }
                        self.diags.push(d);
                        self.res.scopes[m].poisoned.insert(name.name.clone());
                        continue;
                    };
                    if self.check_import_name(m, name, None) {
                        self.res.scopes[m]
                            .builtin_imported
                            .insert(name.name.clone(), b);
                    }
                }
            }
        }
        true
    }

    /// Whether module `m` is the shipped library module `name`.
    fn is_library(&self, m: usize, name: &str) -> bool {
        let module = &self.program.modules[m];
        module.library && module.name == name
    }

    /// Whether `name` may be brought into module `m` (it is not already
    /// taken). Reports it if not.
    pub(super) fn check_import_name(&mut self, m: usize, name: &Ident, item: Option<Item>) -> bool {
        let scope = &self.res.scopes[m];
        let taken = scope
            .own
            .get(&name.name)
            .map(|&i| (i, "defined in this file"))
            .or_else(|| scope.imported.get(&name.name).map(|&i| (i, "imported")));
        if let Some((existing, why)) = taken {
            if Some(existing) == item {
                return false;
            }
            let first = self.item_decl(existing).name_span();
            self.diags.push(
                Diagnostic::error(name.span, format!("`{}` is already {why}", name.name))
                    .with_label(first, "first defined here")
                    .with_note(REBIND_NOTE),
            );
            return false;
        }
        if let Some(b) = Builtin::from_name(&name.name)
            .or_else(|| scope.builtin_imported.get(&name.name).copied())
        {
            if scope.builtin_imported.get(&name.name) == Some(&b) {
                return false;
            }
            self.diags.push(
                Diagnostic::error(
                    name.span,
                    format!("`{}` is already defined as a {}", name.name, b.kind()),
                )
                .with_note(REBIND_NOTE),
            );
            return false;
        }
        true
    }
}
