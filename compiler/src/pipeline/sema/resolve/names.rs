//! Declaration collection: numbering functions and types, module tables.

use super::*;
use crate::constructs::deps::is_dependency;
use crate::constructs::orm::resolve::{is_model, model_id_type};
use crate::constructs::web::check::{form_diagnostics, is_group};

impl<'a> Resolver<'a> {
    /// The declaration an item was declared by.
    pub(super) fn item_decl(&self, item: Item) -> &'a Decl {
        let module = self.module;
        match item {
            Item::Func(f) | Item::Value(f) => self.res.func_decl(module, f),
            Item::Type(t) => self.res.type_decl(module, t),
        }
    }

    /// Number every function, method, property, value and type
    /// declaration, record the top-level names of every module, then bring
    /// in the imports.
    pub(super) fn collect(&mut self) {
        let module = self.module;
        let program = self.program;
        self.res.modules = program.modules.clone();
        self.res.entry = program.entry;
        self.res.scopes = vec![ModScope::default(); program.modules.len()];
        self.res.decl_module = vec![0; module.decls.len()];
        for (m, info) in program.modules.iter().enumerate() {
            for i in info.decls.clone() {
                self.res.decl_module[i] = m;
                self.collect_decl(m, i);
            }
        }
        for m in 0..program.modules.len() {
            self.imports(m);
        }
        for (m, info) in program.modules.iter().enumerate() {
            let decls = &module.decls[info.decls.clone()];
            self.diags
                .extend(form_diagnostics(decls, &self.res.scopes[m]));
        }
    }

    pub(super) fn collect_decl(&mut self, m: usize, i: usize) {
        let module = self.module;
        let decl = &module.decls[i];
        let name = &decl.name;
        // A member's name (`detail posts`) is its group's, not a new one.
        let binds = decl.head != DeclHead::Impl
            && (decl.head != DeclHead::Form
                || is_group(decl)
                || is_model(decl)
                || is_dependency(decl));
        let first = self.res.scopes[m]
            .own
            .get(&name.name)
            .filter(|_| binds)
            .map(|&item| self.item_decl(item));
        let duplicate = first.is_some();
        if let Some(first) = first {
            let message = if first.head == DeclHead::Def && decl.head == DeclHead::Def {
                format!("a function named `{}` is already defined", name.name)
            } else {
                format!("`{}` is already defined", name.name)
            };
            self.diags.push(
                Diagnostic::error(name.span, message)
                    .with_label(first.name.span, "first defined here"),
            );
        } else if let Some(b) = Builtin::from_name(&name.name).filter(|_| binds) {
            self.diags.push(
                Diagnostic::error(
                    name.span,
                    format!("`{}` is already defined as a {}", name.name, b.kind()),
                )
                .with_note(REBIND_NOTE),
            );
        }
        match decl.head {
            // A `group` binds a top-level value (typed `Group` by the
            // checker); other forms bind no name. Their heads are checked
            // once the imports are in (`check_forms`).
            DeclHead::Form if is_group(decl) || is_dependency(decl) => {
                let id = FuncId(self.res.func_locs.len() as u32);
                self.res.func_locs.push(FuncLoc {
                    decl: i,
                    member: None,
                    owner: None,
                });
                if !duplicate {
                    self.res.scopes[m]
                        .own
                        .insert(name.name.clone(), Item::Value(id));
                }
            }
            // A `model` binds its own name and its id type, both types.
            // They share the declaration until the checker lowers them.
            DeclHead::Form if is_model(decl) => {
                self.res.func_locs.push(FuncLoc {
                    decl: i,
                    member: None,
                    owner: None,
                });
                let model = DefId(self.res.type_decls.len() as u32);
                self.res.type_decls.push(i);
                let id_type = model_id_type(decl).map(|id_name| {
                    let id = DefId(self.res.type_decls.len() as u32);
                    self.res.type_decls.push(i);
                    self.res.model_types.insert(id, ModelRole::Id { model });
                    (id, id_name)
                });
                self.res.model_types.insert(
                    model,
                    ModelRole::Model {
                        id: id_type.as_ref().map(|(id, _)| *id),
                    },
                );
                // The first declaration of a name keeps it; the checker
                // reports a model whose id type lost.
                if !duplicate {
                    self.res.scopes[m]
                        .own
                        .insert(name.name.clone(), Item::Type(model));
                }
                if let Some((id, id_name)) = id_type {
                    if !self.res.scopes[m].own.contains_key(&id_name.name) {
                        self.res.scopes[m]
                            .own
                            .insert(id_name.name.clone(), Item::Type(id));
                    }
                }
            }
            // Any other form is a function nobody calls by name.
            DeclHead::Form => self.res.func_locs.push(FuncLoc {
                decl: i,
                member: None,
                owner: None,
            }),
            DeclHead::Hole => {}
            DeclHead::Def | DeclHead::Property | DeclHead::Value | DeclHead::Macro => {
                let id = FuncId(self.res.func_locs.len() as u32);
                self.res.func_locs.push(FuncLoc {
                    decl: i,
                    member: None,
                    owner: None,
                });
                if !duplicate {
                    let item = if decl.head == DeclHead::Value {
                        Item::Value(id)
                    } else {
                        Item::Func(id)
                    };
                    self.res.scopes[m].own.insert(name.name.clone(), item);
                }
            }
            DeclHead::Record
            | DeclHead::Type
            | DeclHead::Enum
            | DeclHead::Contract
            | DeclHead::Module
            | DeclHead::Impl
            | DeclHead::Posting => {
                let id = DefId(self.res.type_decls.len() as u32);
                self.res.type_decls.push(i);
                if !duplicate && decl.head != DeclHead::Impl {
                    self.res.scopes[m]
                        .own
                        .insert(name.name.clone(), Item::Type(id));
                }
                for (k, member) in decl.members.iter().enumerate() {
                    if let Member::Decl(_) = member {
                        self.res.func_locs.push(FuncLoc {
                            decl: i,
                            member: Some(k),
                            owner: Some(id),
                        });
                    }
                }
            }
        }
    }
}
