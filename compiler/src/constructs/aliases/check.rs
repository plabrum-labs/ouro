use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::{AliasState, Checker};
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::types::{DefId, Type};

impl Checker<'_> {
    /// The type an alias stands for, expanding it on first use.
    pub(crate) fn alias_target(&mut self, id: DefId) -> Type {
        let i = id.0 as usize;
        match self.alias_state[i] {
            AliasState::Done => match &self.typed.types[i].kind {
                TypeKind::Alias { target } => target.clone(),
                _ => Type::Error,
            },
            AliasState::Active => {
                let decl = self.typed.res.type_parts(self.tree, id);
                if decl.broken().is_none() {
                    self.err(
                        Diagnostic::error(
                            decl.name().span(),
                            format!("the type alias `{}` refers to itself", decl.name().text()),
                        )
                        .with_note("an alias is just another name for its type, so it can't be part of that type"),
                    );
                }
                Type::Error
            }
            AliasState::Todo => {
                self.alias_state[i] = AliasState::Active;
                let decl = self.typed.res.type_parts(self.tree, id);
                let target = match decl.value() {
                    Some(v) => self.lower(v, decl.broken().is_some()),
                    None => Type::Error,
                };
                self.alias_state[i] = AliasState::Done;
                self.typed.types[i].kind = TypeKind::Alias {
                    target: target.clone(),
                };
                target
            }
        }
    }
}
