//! Import resolution.

use super::*;
use crate::constructs::deps::DEPENDENCY_WORD;
use crate::constructs::orm::MODEL_WORD;
use crate::constructs::web::check::is_form_word;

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
            // Any import of the shipped `json` module can reach `Names`.
            if self.is_library(target, "json") {
                if let Some(&Item::Type(n)) = self.res.scopes[target].own.get("Names") {
                    self.res.scopes[m].json_names = Some(n);
                }
            }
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
                        // `from ledger import posting`: the `posting` form,
                        // checked against the module's `PostingRule`.
                        if name.name == "posting" {
                            if let Some(contract) = self.posting_contract(target) {
                                self.res.scopes[m].posting = Some(contract);
                                continue;
                            }
                        }
                        // `from web import group`: a form word, only from
                        // the shipped `web` module.
                        // `from orm import model`: the `model` form, only
                        // from the shipped `orm` module.
                        if name.name == MODEL_WORD && self.is_library(target, "orm") {
                            if self.check_import_name(m, name, None) {
                                self.res.scopes[m].forms.insert(name.name.clone());
                            }
                            continue;
                        }
                        // `from deps import dependency`: only from `deps`.
                        if name.name == DEPENDENCY_WORD && self.is_library(target, "deps") {
                            if self.check_import_name(m, name, None) {
                                self.res.scopes[m].forms.insert(name.name.clone());
                                if let Some(&Item::Type(d)) =
                                    self.res.scopes[target].own.get("Dependency")
                                {
                                    self.res.scopes[m].dependency_type = Some(d);
                                }
                            }
                            continue;
                        }
                        if is_form_word(&name.name) && self.is_library(target, "web") {
                            if self.check_import_name(m, name, None) {
                                self.res.scopes[m].forms.insert(name.name.clone());
                                if let Some(&Item::Type(g)) =
                                    self.res.scopes[target].own.get("Group")
                                {
                                    self.res.scopes[m].web_group = Some(g);
                                }
                            }
                            continue;
                        }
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
                        // `from json import Json`: the built-in contract,
                        // only from the shipped `json` module.
                        if name.name == "Json" && self.is_library(target, "json") {
                            if let Some(&Item::Type(error)) =
                                self.res.scopes[target].own.get("ValidationError")
                            {
                                if self.check_import_name(m, name, None) {
                                    self.res.scopes[m].json = Some(error);
                                }
                                continue;
                            }
                        }
                        let Some(&item) = self.res.scopes[target].own.get(&name.name) else {
                            let mut d = Diagnostic::error(
                                name.span,
                                format!("module `{target_name}` has no name `{}`", name.name),
                            );
                            let own = self.res.scopes[target].own.keys().map(String::as_str);
                            if let Some(s) = did_you_mean(&name.name, own) {
                                d = d.with_note(format!("did you mean `{s}`?"));
                            }
                            self.diags.push(d);
                            self.res.scopes[m].poisoned.insert(name.name.clone());
                            continue;
                        };
                        let decl = self.item_decl(item);
                        if let Some(private) = decl.private {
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

    /// An import of a built-in module (`math`): bring its names in. Returns
    /// whether the import named one.
    pub(super) fn builtin_import(&mut self, m: usize, import: &Import) -> bool {
        let (ImportKind::Module(path) | ImportKind::From { path, .. }) = &import.kind;
        let dotted = path.dotted();
        let is_regex = dotted == REGEX_MODULE || dotted == MACROS_HOST;
        // `ouro_regex` and `ouro_macros` are internal: only library modules
        // can import them.
        if dotted != MATH_MODULE && !(is_regex && self.program.modules[m].library) {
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
                        let all = if dotted == MACROS_HOST {
                            vec!["host_definition"]
                        } else if is_regex {
                            vec!["full_match"]
                        } else {
                            Builtin::MATH.iter().map(|b| b.name()).collect()
                        };
                        if let Some(s) = did_you_mean(&name.name, all) {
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

    /// The contract `PostingRule` declared in module `m`, if it declares
    /// one: what the `posting` form checks against.
    pub(super) fn posting_contract(&self, m: usize) -> Option<DefId> {
        match self.res.scopes[m].own.get("PostingRule")? {
            Item::Type(id) if self.res.type_decl(self.module, *id).head == DeclHead::Contract => {
                Some(*id)
            }
            _ => None,
        }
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
            let first = self.item_decl(existing).name.span;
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
