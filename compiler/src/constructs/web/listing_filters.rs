//! `filters=` of a listing: which columns a request may filter by, and the
//! kind of filter each one takes (decided by the column's type).

use std::collections::HashMap;

use super::listing::PickedColumn;
use crate::constructs::json::names::camel;
use crate::constructs::orm::columns::ColumnRef;
use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::Decl;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::TypeKind;
use crate::pipeline::sema::resolve::{FuncId, ModelRole};
use crate::pipeline::sema::types::Type;

/// The filter a column takes. Codegen turns it into a runtime `FilterKind`.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterSpec {
    pub kind: FilterSpecKind,
    /// `T | None`: `is_null` filters are accepted too.
    pub nullable: bool,
}

/// What kind of values a filter column holds.
#[derive(Clone, Debug, PartialEq)]
pub enum FilterSpecKind {
    /// `str`.
    Text,
    /// A payload-free enum, with its case names.
    Enum(Vec<String>),
    /// `int` (`int` true) or `float`.
    Range {
        int: bool,
    },
    Date,
    DateTime,
    Boolean,
    /// A model's id type, with an `int` (true) or `str` base.
    Ids {
        int: bool,
    },
}

const SUPPORTED: &str = "filter `str`, `int`, `float`, `bool`, `Date`, `DateTime`, payload-free enum and model id columns, each optionally `| None`";

impl Checker<'_> {
    /// The `filters=` setting of listing `id`: no `.desc`, supported column
    /// types, and distinct request names. The columns and their filter
    /// specs go to `Typed::listing_filters`.
    pub(crate) fn listing_filters(&mut self, id: FuncId, decl: &Decl) {
        let Some(picked) = self.listing_columns(id, decl, "filters") else {
            return;
        };
        let mut out: Vec<(ColumnRef, FilterSpec)> = Vec::new();
        // The first column of each request name, as snake case and camelCase.
        let mut names: HashMap<String, crate::driver::span::Span> = HashMap::new();
        for PickedColumn { col, ty, span } in picked {
            let (inner, nullable) = match &ty {
                Type::Optional(b) => ((**b).clone(), true),
                t => (t.clone(), false),
            };
            let Some(kind) = self.filter_kind(&inner) else {
                self.err(
                    Diagnostic::error(span, format!("`{}` has no filters", dotted(&col)))
                        .with_primary_label(format!("this column is `{ty}`"))
                        .with_note(SUPPORTED),
                );
                continue;
            };
            let snake = dotted(&col);
            let camel_name = snake.split('.').map(camel).collect::<Vec<_>>().join(".");
            let first = names
                .get(&snake)
                .or_else(|| names.get(&camel_name))
                .copied();
            if let Some(first) = first {
                self.err(
                    Diagnostic::error(
                        span,
                        format!("two filter columns are named `{snake}` in a request"),
                    )
                    .with_label(first, "the first one is here")
                    .with_note("a request names a filter column by its dotted path, in snake case or camelCase; drop one of them"),
                );
                continue;
            }
            names.insert(snake, span);
            names.insert(camel_name, span);
            out.push((col, FilterSpec { kind, nullable }));
        }
        self.typed.listing_filters.insert(id, out);
    }

    /// The filter kind of a column of type `t` (not optional), if it has one.
    fn filter_kind(&self, t: &Type) -> Option<FilterSpecKind> {
        Some(match t {
            Type::Str => FilterSpecKind::Text,
            Type::Int => FilterSpecKind::Range { int: true },
            Type::Float => FilterSpecKind::Range { int: false },
            Type::Date => FilterSpecKind::Date,
            Type::DateTime => FilterSpecKind::DateTime,
            Type::Bool => FilterSpecKind::Boolean,
            Type::Named(id, _, _) => {
                if let Some(ModelRole::Id { .. }) = self.typed.res.model_types.get(id) {
                    return match self.typed.wrapped_base(*id)? {
                        Type::Int => Some(FilterSpecKind::Ids { int: true }),
                        Type::Str => Some(FilterSpecKind::Ids { int: false }),
                        _ => None,
                    };
                }
                match &self.typed.types[id.0 as usize].kind {
                    TypeKind::Enum(e) if e.variants.iter().all(|v| v.fields.is_empty()) => {
                        FilterSpecKind::Enum(e.variants.iter().map(|v| v.name.clone()).collect())
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
}

/// The request name of a column: its dotted path (`author.handle`).
fn dotted(col: &ColumnRef) -> String {
    let mut parts: Vec<&str> = col.path.iter().map(String::as_str).collect();
    parts.push(&col.field);
    parts.join(".")
}
