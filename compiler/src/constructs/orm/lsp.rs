//! Hover and go-to-definition for models: the word `model`, the model name,
//! its id type, its fields (the columns) and `session.add/update/delete`.

use crate::driver::span::Span;
use crate::lsp::nav::{method_calls, Found};
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::{ModelRole, Res};
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::sema::types::{DefId, Type};
use crate::Analysis;

use super::model::ModelInfo;
use super::resolve::is_model;
use super::session::SessionOp;

/// The models of the program with their declarations.
fn models(a: &Analysis) -> impl Iterator<Item = (DefId, &Decl, &ModelInfo)> {
    a.typed.models.iter().map(|(&id, info)| {
        let decl = a.typed.res.type_decl(&a.module, id);
        (id, decl, info)
    })
}

/// The id type name of every model, which hover and navigation describe.
pub fn names(a: &Analysis) -> Vec<Span> {
    let mut out: Vec<Span> = method_calls(&a.module)
        .into_iter()
        .filter(|(_, call)| matches!(a.typed.calls.get(call), Some(CallKind::Session(..))))
        .map(|(name, _)| name)
        .collect();
    out.extend(super::lsp_query::names(a));
    for (_, decl, _) in models(a) {
        out.extend(decl.form.iter().map(|f| f.word.span));
        out.extend(
            decl.params
                .iter()
                .flatten()
                .filter(|p| p.default.is_some())
                .map(|p| p.name.span),
        );
        out.extend(super::resolve::model_id_type(decl).map(|i| i.span));
    }
    out
}

/// What the model word, name, id type, field or session method at `span` is.
pub fn describe(a: &Analysis, span: Span) -> Option<Found> {
    let found = |hover: String, definition: Option<Span>| {
        Some(Found {
            span,
            hover: Some(hover),
            definition,
        })
    };
    if let Some(f) = session_hover(a, span).or_else(|| super::lsp_query::describe(a, span)) {
        return Some(f);
    }
    for (id, decl, info) in models(a) {
        let Some(form) = decl.form.as_ref().filter(|_| is_model(decl)) else {
            continue;
        };
        if span == form.word.span {
            let orm = a
                .typed
                .res
                .modules
                .iter()
                .find(|m| m.library && m.name == "legacy_orm");
            return found(
                "form model (from orm)\n\nDeclares a table in SQLite: a record whose fields are its columns, and an id type of its own. Write `model User(table=\"users\"):` and an `id: UserId` field; `UserId` is declared by the model."
                    .to_string(),
                orm.map(|m| Span::point(m.file, 0)),
            );
        }
        if let Some(p) = decl
            .params
            .iter()
            .flatten()
            .find(|p| p.default.is_some() && p.name.span == span)
        {
            return found(
                format!(
                    "table: str\n\nThe SQLite table of `{}`; a string literal, unique in the program.",
                    decl.name.name
                ),
                Some(p.name.span),
            );
        }
        for m in &decl.members {
            let Member::Field(f) = m else { continue };
            if f.name.span == span {
                return found(field_hover(a, id, info, &f.name.name), Some(span));
            }
        }
    }
    let t = type_at(a, span)?;
    let ty = &a.typed.types[t.0 as usize];
    match a.typed.res.model_types.get(&t)? {
        ModelRole::Model { .. } => {
            let info = a.typed.models.get(&t)?;
            found(model_hover(a, t, info), Some(ty.span))
        }
        ModelRole::Id { model } => found(
            format!(
                "record {}(int)\n\nThe id type of model {}: the `id` column, an `int` primary key.",
                ty.name, a.typed.types[model.0 as usize].name
            ),
            Some(ty.span),
        ),
    }
}

/// The model or id type that `span` names, as a use or as its declaration.
fn type_at(a: &Analysis, span: Span) -> Option<DefId> {
    let res = &a.typed.res;
    let t = match res.uses.get(&span) {
        Some(&Res::Type(t)) => Some(t),
        _ => a.typed.type_refs.get(&span).copied(),
    }
    .or_else(|| {
        a.typed
            .types
            .iter()
            .position(|t| t.span == span)
            .map(|i| DefId(i as u32))
    })?;
    res.model_types.contains_key(&t).then_some(t)
}

/// The SQL column of a record field: name, type, constraints.
fn column(a: &Analysis, name: &str, ty: &Type) -> String {
    if name == "id" {
        return "id INTEGER PRIMARY KEY".to_string();
    }
    let (inner, optional) = match ty {
        Type::Optional(t) => (&**t, true),
        t => (t, false),
    };
    let mut base = inner;
    while let Type::Named(id, ..) = base {
        match a.typed.wrapped_base(*id) {
            Some(b) => base = b,
            None => break,
        }
    }
    let sql = match base {
        Type::Int | Type::Bool => "INTEGER",
        Type::Float => "REAL",
        _ => "TEXT",
    };
    let mut col = format!("{name} {sql}");
    if !optional {
        col.push_str(" NOT NULL");
    }
    if let Some(table) = target_table(a, inner) {
        col.push_str(&format!(" REFERENCES {table}(id)"));
    }
    col
}

/// The table an id type points at, when `ty` is the id type of a model.
fn target_table(a: &Analysis, ty: &Type) -> Option<String> {
    let Type::Named(id, ..) = ty else { return None };
    let ModelRole::Id { model } = a.typed.res.model_types.get(id)? else {
        return None;
    };
    a.typed.models.get(model)?.table.clone()
}

fn model_hover(a: &Analysis, id: DefId, info: &ModelInfo) -> String {
    let name = &a.typed.types[id.0 as usize].name;
    let table = info.table.as_deref().unwrap_or("?");
    let mut out = format!("model {name}(table=\"{table}\")\n\ntable {table}:");
    if let Some(rec) = a.typed.record(id) {
        for f in &rec.fields {
            out.push_str(&format!(
                "\n    {}    ({}: {})",
                column(a, &f.name, &f.ty),
                f.name,
                f.ty
            ));
        }
    }
    out
}

/// A field of a model: its column, and for a relationship the foreign key.
fn field_hover(a: &Analysis, model: DefId, info: &ModelInfo, name: &str) -> String {
    let rec = a.typed.record(model);
    let lowered = if info.relations.iter().any(|r| r == name) {
        format!("{name}_id")
    } else {
        name.to_string()
    };
    let Some(f) = rec.and_then(|r| r.fields.iter().find(|f| f.name == lowered)) else {
        return format!(
            "{name}: a field of {}",
            a.typed.types[model.0 as usize].name
        );
    };
    let col = column(a, &f.name, &f.ty);
    if lowered == name {
        return format!("column {col}\n\nStored as `{}`.", f.ty);
    }
    let (inner, optional) = match &f.ty {
        Type::Optional(t) => (&**t, true),
        t => (t, false),
    };
    let target = target_table(a, inner).unwrap_or_else(|| "?".to_string());
    let none = if optional {
        " The column can be NULL: the relationship is optional."
    } else {
        ""
    };
    format!(
        "relationship {name}\n\ncolumn {col}\nforeign key {lowered} -> {target}(id)\n\nStored as `{lowered}: {}`; write `{lowered}=` in `add` and `update`.{none}",
        f.ty
    )
}

/// Hover on `add`, `update` or `delete` of `session.<op>(...)`.
fn session_hover(a: &Analysis, span: Span) -> Option<Found> {
    let (_, call) = method_calls(&a.module)
        .into_iter()
        .find(|(n, _)| *n == span)?;
    let CallKind::Session(op, model) = a.typed.calls.get(&call)? else {
        return None;
    };
    let m = &a.typed.types[model.0 as usize].name;
    let hover = match op {
        SessionOp::Add => format!(
            "def add(self, {m}, column=value, ...) -> {m}\n\nInserts a row (INSERT) and returns it with its new id. Columns are named as stored (`author_id=`); omitted columns take their default."
        ),
        SessionOp::Update => format!(
            "def update(self, row: {m}, column=value, ...) -> {m}\n\nChanges the columns given (UPDATE ... WHERE id=?) and returns the new row. Traps if the row no longer exists."
        ),
        SessionOp::Delete => format!(
            "def delete(self, row: {m}) -> None\n\nRemoves the row (DELETE ... WHERE id=?). Traps if the row no longer exists."
        ),
        SessionOp::Query => format!(
            "def query(self, {m}) -> Query[{m}]\n\nStarts a query on the table of `{m}`."
        ),
    };
    let session = a
        .typed
        .types
        .iter()
        .enumerate()
        .find(|(i, t)| {
            t.name == "Session" && {
                let module = &a.typed.res.modules[a.typed.res.type_module(DefId(*i as u32))];
                module.library && module.name == "legacy_orm"
            }
        })
        .map(|(_, t)| t.span);
    Some(Found {
        span,
        hover: Some(hover),
        definition: session,
    })
}
