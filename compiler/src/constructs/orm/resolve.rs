//! Resolving models: which declarations are models, and the names a model
//! binds in its module (its own and its id type's).

use crate::pipeline::ast::*;

use super::MODEL_WORD;

/// Whether `decl` is a `model` declaration.
pub fn is_model(decl: &Decl) -> bool {
    decl.form
        .as_ref()
        .is_some_and(|f| f.word.name == MODEL_WORD)
}

/// The name of the type of the `id` field of a model (`id: UserId` gives
/// `UserId`), if it has one written as a plain name.
pub fn model_id_type(decl: &Decl) -> Option<Ident> {
    decl.members.iter().find_map(|m| match m {
        Member::Field(f) if f.name.name == "id" => match &f.ty.kind {
            // A lower-case name is `int` or `str`: step 3 reports it.
            TypeExprKind::Name { name, args }
                if args.is_empty() && name.name.starts_with(char::is_uppercase) =>
            {
                Some(name.clone())
            }
            _ => None,
        },
        _ => None,
    })
}
