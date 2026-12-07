//! Hover and go-to-definition for queries: the query methods
//! (`session.query(Post).where(...)`) and the column references inside them
//! (`Post.author.name`).

use crate::driver::span::Span;
use crate::lsp::nav::{method_calls, Found};
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::ModelRole;
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::sema::types::{DefId, Type};
use crate::Analysis;

use super::columns::ColumnRef;
use super::query::QueryOp;

/// The method names of every query call and the name of every column
/// segment, which hover and navigation describe.
pub fn names(a: &Analysis) -> Vec<Span> {
    let mut out: Vec<Span> = method_calls(&a.module)
        .into_iter()
        .filter(|(_, call)| matches!(a.typed.calls.get(call), Some(CallKind::Query(..))))
        .map(|(name, _)| name)
        .collect();
    out.extend(
        a.typed
            .columns
            .values()
            .flat_map(|c| c.spans.iter().copied()),
    );
    out.extend(a.typed.relation_reads.keys().map(|e| read_name(a, *e)));
    out
}

/// The span of the relationship name in a `post.author` read at `e`.
fn read_name(a: &Analysis, e: Span) -> Span {
    let name = &a.typed.relation_reads[&e].1;
    Span::new(e.file, e.end - name.len(), e.end)
}

/// Whether `c` is an argument of `.load`.
fn is_load_path(a: &Analysis, c: &ColumnRef) -> bool {
    a.typed.loads.values().flatten().any(|l| l == c)
}

/// What the query method or column segment at `span` is.
pub fn describe(a: &Analysis, span: Span) -> Option<Found> {
    if let Some(f) = method_hover(a, span) {
        return Some(f);
    }
    if let Some(f) = read_hover(a, span) {
        return Some(f);
    }
    let col = a.typed.columns.values().find(|c| c.spans.contains(&span))?;
    column_hover(a, col, span)
}

fn name_of(a: &Analysis, id: DefId) -> &str {
    &a.typed.types[id.0 as usize].name
}

fn table_of(a: &Analysis, id: DefId) -> String {
    a.typed
        .models
        .get(&id)
        .and_then(|m| m.table.clone())
        .unwrap_or_else(|| "?".to_string())
}

/// The signature and SQL shape of a query method.
fn method_text(op: QueryOp, m: &str) -> (String, &'static str) {
    let q = format!("Query[{m}]");
    match op {
        QueryOp::Where => (
            format!("{q}.where(condition: bool) -> {q}"),
            "WHERE ... AND ...: each `where` adds a condition, joined with AND.",
        ),
        QueryOp::Load => (
            format!("{q}.load(*relationships) -> {q}"),
            "JOIN ...: loads each relationship with the rows, so `post.author` can be read. A path such as `Post.author.team` loads every hop; the join is a LEFT JOIN once a hop is optional.",
        ),
        QueryOp::OrderBy => (
            format!("{q}.order_by(*columns) -> {q}"),
            "ORDER BY ..., ... DESC: end a column with `.desc` for descending. A later `order_by` replaces the earlier one.",
        ),
        QueryOp::Limit => (
            format!("{q}.limit(n: int) -> {q}"),
            "LIMIT ?: at most `n` rows. A negative `n` traps.",
        ),
        QueryOp::Offset => (
            format!("{q}.offset(n: int) -> {q}"),
            "OFFSET ?: skips `n` rows. A negative `n` traps.",
        ),
        QueryOp::Select => (
            format!("{q}.select(column: T) -> Query[T]"),
            "SELECT <column> FROM ...: one column; call it last, then only `all`, `first`, `count`, `exists` or `in`.",
        ),
        QueryOp::All => (
            format!("{q}.all() -> list[{m}]"),
            "SELECT * FROM ...: runs the query and returns every row.",
        ),
        QueryOp::First => (
            format!("{q}.first() -> {m} | None"),
            "SELECT * FROM ... LIMIT 1: the first row, or None.",
        ),
        QueryOp::Count => (
            format!("{q}.count() -> int"),
            "SELECT COUNT(*) FROM (...): the number of rows, after limit and offset.",
        ),
        QueryOp::Exists => (
            format!("{q}.exists() -> bool"),
            "SELECT EXISTS(...): whether any row matches.",
        ),
        QueryOp::Update => (
            format!("{q}.update(column=value, ...) -> int"),
            "UPDATE ... WHERE id IN (SELECT ...): changes the matching rows and returns how many. Values may use the model's columns.",
        ),
        QueryOp::Delete => (
            format!("{q}.delete() -> int"),
            "DELETE ... WHERE id IN (SELECT ...): removes the matching rows and returns how many.",
        ),
        QueryOp::Map => (
            format!("{q}.map(f) -> MappedQuery"),
            "Transforms each row with `f`. The result is not run here: only a listing can return it, and the listing runs the query, paging and sorting in SQL.",
        ),
    }
}

/// The `orm` library's `Query` declaration.
fn query_decl(a: &Analysis) -> Option<Span> {
    a.typed.types.iter().enumerate().find_map(|(i, t)| {
        let module = &a.typed.res.modules[a.typed.res.type_module(DefId(i as u32))];
        (t.name == "Query" && module.library && module.name == "legacy_orm").then_some(t.span)
    })
}

fn method_hover(a: &Analysis, span: Span) -> Option<Found> {
    let (_, call) = method_calls(&a.module)
        .into_iter()
        .find(|(n, _)| *n == span)?;
    let CallKind::Query(op, model) = a.typed.calls.get(&call)? else {
        return None;
    };
    let m = model.map_or("T", |m| name_of(a, m));
    let (sig, sql) = method_text(*op, m);
    Some(Found {
        span,
        hover: Some(format!("{sig}\n\n{sql}")),
        definition: query_decl(a),
    })
}

/// One relationship hop: the model it leads to, the join and whether the
/// join is a LEFT JOIN.
struct Hop {
    target: DefId,
    alias: String,
    join: String,
    left: bool,
}

/// The model a relationship `field` of `model` points to, and whether it is
/// optional.
fn relation(a: &Analysis, model: DefId, field: &str) -> Option<(DefId, bool)> {
    let ty = &a
        .typed
        .record(model)?
        .fields
        .iter()
        .find(|f| f.name == format!("{field}_id"))?
        .ty;
    let Type::Named(id, ..) = ty.without_none() else {
        return None;
    };
    match a.typed.res.model_types.get(id)? {
        ModelRole::Id { model } => Some((*model, ty.is_optional())),
        ModelRole::Model { .. } => None,
    }
}

/// The joins `c`'s relationship path needs, in order.
fn hops(a: &Analysis, c: &ColumnRef) -> Vec<(DefId, Hop)> {
    let mut out = Vec::new();
    let mut cur = c.model;
    let mut from = table_of(a, cur);
    let mut left = false;
    for f in &c.path {
        let Some((target, optional)) = relation(a, cur, f) else {
            break;
        };
        left |= optional;
        let alias = format!("{from}_{f}");
        let join = format!(
            "{} {} AS {alias} ON {alias}.id = {from}.{f}_id",
            if left { "LEFT JOIN" } else { "JOIN" },
            table_of(a, target),
        );
        out.push((
            cur,
            Hop {
                target,
                alias: alias.clone(),
                join,
                left,
            },
        ));
        from = alias;
        cur = target;
    }
    out
}

/// The declaration name of `field` in the model `model`.
fn field_decl(a: &Analysis, model: DefId, field: &str) -> Option<Span> {
    let decl = a.typed.res.type_decl(&a.module, model);
    decl.members.iter().find_map(|m| match m {
        Member::Field(f) if f.name.name == field => Some(f.name.span),
        _ => None,
    })
}

/// A relationship read: `post.author`.
fn read_hover(a: &Analysis, span: Span) -> Option<Found> {
    let (_, (model, name)) = a
        .typed
        .relation_reads
        .iter()
        .find(|(e, _)| read_name(a, **e) == span)?;
    let (target, optional) = relation(a, model.to_owned(), name)?;
    let ty = if optional {
        format!("{} | None", name_of(a, target))
    } else {
        name_of(a, target).to_string()
    };
    Some(Found {
        span,
        hover: Some(format!(
            "relationship {name}: {ty}\n\nStored as `{name}_id`; the row is only there if the query loaded it: `.load({}.{name})`.",
            name_of(a, *model)
        )),
        definition: field_decl(a, *model, name),
    })
}

fn column_hover(a: &Analysis, c: &ColumnRef, span: Span) -> Option<Found> {
    let idx = c.spans.iter().position(|s| *s == span)?;
    let hops = hops(a, c);
    let join_lines = |n: usize| -> String {
        hops[..n]
            .iter()
            .map(|(_, h)| format!("\n{}", h.join))
            .collect()
    };
    if idx < c.path.len() {
        // A relationship the path crosses.
        let (owner, hop) = hops.get(idx)?;
        let hover = format!(
            "relationship {}: {}\n\nJoins `{}` on the way to the column:{}",
            c.path[idx],
            name_of(a, hop.target),
            table_of(a, hop.target),
            join_lines(idx + 1),
        );
        return Some(Found {
            span,
            hover: Some(hover),
            definition: field_decl(a, *owner, &c.path[idx]),
        });
    }
    let owner = hops.last().map_or(c.model, |(_, h)| h.target);
    if idx > c.path.len() {
        return Some(Found {
            span,
            hover: Some(
                "desc\n\nDescending order: `ORDER BY <column> DESC`. `order_by` and a listing's `sort=` take it."
                    .to_string(),
            ),
            definition: None,
        });
    }
    if is_load_path(a, c) {
        let hop = relation(a, owner, &c.field)?;
        let left = hops.last().is_some_and(|(_, h)| h.left) || hop.1;
        let alias = hops
            .last()
            .map_or_else(|| table_of(a, owner), |(_, h)| h.alias.clone());
        let join = format!(
            "{} {} AS {alias}_{f} ON {alias}_{f}.id = {alias}.{f}_id",
            if left { "LEFT JOIN" } else { "JOIN" },
            table_of(a, hop.0),
            f = c.field,
        );
        let ty = if hop.1 {
            format!("{} | None", name_of(a, hop.0))
        } else {
            name_of(a, hop.0).to_string()
        };
        return Some(Found {
            span,
            hover: Some(format!(
                "relationship {}: {ty}\n\nLoaded with:{}\n{join}",
                c.field,
                join_lines(hops.len())
            )),
            definition: field_decl(a, owner, &c.field),
        });
    }
    // The column itself.
    let relation = a
        .typed
        .models
        .get(&owner)
        .is_some_and(|m| m.relations.contains(&c.field));
    let stored = if relation {
        format!("{}_id", c.field)
    } else {
        c.field.clone()
    };
    let table = hops
        .last()
        .map_or_else(|| table_of(a, owner), |(_, h)| h.alias.clone());
    let ty = a
        .typed
        .record(owner)?
        .fields
        .iter()
        .find(|f| f.name == stored)?
        .ty
        .clone();
    let left = hops.last().is_some_and(|(_, h)| h.left);
    let ty = if left && !ty.is_optional() {
        Type::Optional(Box::new(ty))
    } else {
        ty
    };
    let mut hover = format!("{table}.{stored}: {ty}");
    if hops.is_empty() {
        hover.push_str(&format!("\n\nA column of `{}`.", table_of(a, owner)));
    } else {
        hover.push_str(&format!(
            "\n\nA column of `{}`, reached through a join:{}",
            table_of(a, owner),
            join_lines(hops.len())
        ));
        if left {
            hover.push_str("\n\nThe join is a LEFT JOIN, so the column can be None.");
        }
    }
    Some(Found {
        span,
        hover: Some(hover),
        definition: field_decl(a, owner, &c.field),
    })
}
