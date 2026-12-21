//! Declaration collection: numbering functions and types, module tables.

use super::*;

impl<'a> Resolver<'a> {
    /// The declaration an item was declared by.
    pub(super) fn item_decl(&self, item: Item) -> v::DeclParts<'a> {
        let tree = self.tree;
        v::DeclParts(match item {
            Item::Func(f) | Item::Value(f) => self.res.func_node(tree, f),
            Item::Type(t) => self.res.type_node(tree, t),
        })
    }

    /// Number every function, method, property, value and type
    /// declaration, record the top-level names of every module, then bring
    /// in the imports.
    pub(super) fn collect(&mut self) {
        let program = self.program;
        self.res.modules = program.modules.clone();
        self.res.entry = program.entry;
        self.res.scopes = vec![ModScope::default(); program.modules.len()];
        self.res.decl_module = vec![0; self.tree.len()];
        for (m, info) in program.modules.iter().enumerate() {
            for i in info.decls.clone() {
                self.res.decl_module[i] = m;
                self.collect_decl(m, i);
            }
        }
        for m in 0..program.modules.len() {
            self.imports(m);
        }
    }

    pub(super) fn collect_decl(&mut self, m: usize, i: usize) {
        let node = &self.tree[i];
        let decl = v::DeclParts(node);
        let name = decl.name_text();
        let name_span = decl.name_span();
        let binds = !matches!(node.kind, Kind::Impl | Kind::Use);
        let first = self.res.scopes[m]
            .own
            .get(&name)
            .filter(|_| binds)
            .map(|&item| self.item_decl(item));
        let duplicate = first.is_some();
        if let Some(first) = first {
            let message = if first.kind() == Kind::Def && node.kind == Kind::Def {
                format!("a function named `{name}` is already defined")
            } else {
                format!("`{name}` is already defined")
            };
            self.diags.push(
                Diagnostic::error(name_span, message)
                    .with_label(first.name_span(), "first defined here"),
            );
        } else if let Some(b) = Builtin::from_name(&name).filter(|_| binds) {
            self.diags.push(
                Diagnostic::error(
                    name_span,
                    format!("`{name}` is already defined as a {}", b.kind()),
                )
                .with_note(REBIND_NOTE),
            );
        }
        match node.kind {
            // Any other form is a function nobody calls by name.
            Kind::Use => self.res.func_locs.push(FuncLoc {
                decl: i,
                member: None,
                owner: None,
            }),
            Kind::Hole => {}
            Kind::Def | Kind::Property | Kind::Value | Kind::Macro => {
                let id = FuncId(self.res.func_locs.len() as u32);
                self.res.func_locs.push(FuncLoc {
                    decl: i,
                    member: None,
                    owner: None,
                });
                if !duplicate {
                    if decl.private().is_some() {
                        self.res.scopes[m].private.insert(name.clone());
                    }
                    let item = if node.kind == Kind::Value {
                        Item::Value(id)
                    } else {
                        Item::Func(id)
                    };
                    self.res.scopes[m].own.insert(name, item);
                }
            }
            _ => {
                let id = DefId(self.res.type_decls.len() as u32);
                self.res.type_decls.push(i);
                if !duplicate && node.kind != Kind::Impl {
                    if decl.private().is_some() {
                        self.res.scopes[m].private.insert(name.clone());
                    }
                    self.res.scopes[m].own.insert(name, Item::Type(id));
                }
                for (k, member) in decl.members().items().enumerate() {
                    if let v::Member::Decl(_) = member {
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
