//! What the checker knows about a model.

use crate::pipeline::sema::types::DefId;

/// The facts about one `model` declaration, kept in `Typed::models` under the
/// model's own [`DefId`].
#[derive(Clone, Debug, Default)]
pub struct ModelInfo {
    /// The `table="..."` setting, if it is a string literal.
    pub table: Option<String>,
    /// The model's id type.
    pub id_type: Option<DefId>,
    /// The relationship fields as the model declares them (`author`), each
    /// stored as a record field `<name>_id`.
    pub relations: Vec<String>,
}
