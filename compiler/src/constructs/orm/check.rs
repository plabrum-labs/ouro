//! `impl Checker` for models: each model becomes a nominal record with an id
//! type of its own, and everything wrong with the declaration is reported.
//!
//! A relationship field `author: User` is stored as the record field
//! `author_id: UserId` (`User | None` as `UserId | None`); reading `author` is
//! an error, because relationships are loaded by queries.

use std::collections::HashMap;

use crate::constructs::orm::model::ModelInfo;
use crate::constructs::orm::resolve::is_model;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::{Checker, Ctx};
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::{Item, ModelRole};
use crate::pipeline::sema::types::{DefId, Type};

const STORABLE: &str =
    "a column holds `int`, `float`, `str`, `bool`, `Date`, `DateTime`, an enum without payloads, another model, or one of those or `None`";

impl Checker<'_> {
    /// The kind of the type that `role` says a model declaration binds: the
    /// model is a record whose fields are filled in by [`Checker::models`], its
    /// id type a record wrapping an `int`.
    pub(crate) fn model_type_kind(&self, id: DefId) -> Option<TypeKind> {
        match self.typed.res.model_types.get(&id)? {
            ModelRole::Model { .. } => Some(TypeKind::Record(RecordInfo::default())),
            ModelRole::Id { .. } => Some(TypeKind::Record(RecordInfo {
                base: Some(Type::Int),
                ..RecordInfo::default()
            })),
        }
    }

    /// Fill in every model's record and report its mistakes. Runs after the
    /// enums are known, since a field may be one.
    pub(crate) fn models(&mut self) {
        let module = self.module;
        let mut tables: HashMap<String, Span> = HashMap::new();
        for i in 0..self.typed.res.type_decls.len() {
            let id = DefId(i as u32);
            let Some(&ModelRole::Model { id: id_type }) = self.typed.res.model_types.get(&id)
            else {
                continue;
            };
            let decl = self.typed.res.type_decl(module, id);
            if !is_model(decl) {
                continue;
            }
            let table = self.model_settings(decl, &mut tables);
            self.model_id_type_ok(id, id_type, decl);
            let (info, relations) = self.model_fields(decl);
            self.typed.types[i].kind = TypeKind::Record(info);
            self.typed.models.insert(
                id,
                ModelInfo {
                    table,
                    id_type,
                    relations,
                },
            );
        }
    }

    /// The `table` setting; any other setting, or a missing or non-literal
    /// table, is an error.
    fn model_settings(
        &mut self,
        decl: &Decl,
        tables: &mut HashMap<String, Span>,
    ) -> Option<String> {
        let mut table: Option<String> = None;
        let mut seen = false;
        for p in decl.params.iter().flatten() {
            let Some(value) = &p.default else {
                self.err(
                    Diagnostic::error(p.name.span, "a setting is written `name=value`")
                        .with_note("a model has one setting: `table=\"users\"`"),
                );
                continue;
            };
            if p.name.name != "table" {
                self.err(
                    Diagnostic::error(
                        p.name.span,
                        format!("a model has no setting named `{}`", p.name.name),
                    )
                    .with_note("the only setting is `table=\"...\"`"),
                );
                continue;
            }
            seen = true;
            match &value.kind {
                ExprKind::Str(s) => {
                    if let Some(&first) = tables.get(s) {
                        self.err(
                            Diagnostic::error(
                                value.span,
                                format!("the table `{s}` is already used"),
                            )
                            .with_label(first, "first used here")
                            .with_note("each model has a table of its own"),
                        );
                    } else {
                        tables.insert(s.clone(), value.span);
                    }
                    table = Some(s.clone());
                }
                ExprKind::Error => {}
                _ => self.err(
                    Diagnostic::error(value.span, "the table name must be a string literal")
                        .with_note("write `table=\"users\"`"),
                ),
            }
        }
        if !seen && !decl.header_error {
            self.err(
                Diagnostic::error(decl.name.span, "a model needs a `table` setting")
                    .with_note(format!("write `model {}(table=\"...\"):`", decl.name.name)),
            );
        }
        table
    }

    /// The id type must be a new name that no other declaration or model has.
    fn model_id_type_ok(&mut self, model: DefId, id_type: Option<DefId>, decl: &Decl) {
        let Some(field) = id_field(decl) else {
            self.err(
                Diagnostic::error(
                    decl.name.span,
                    format!("the model `{}` has no `id` field", decl.name.name),
                )
                .with_note("add `id: <Name>Id`: the id type is declared by the model"),
            );
            return;
        };
        if let Some(default) = &field.default {
            self.err(
                Diagnostic::error(default.span, "`id` has no default")
                    .with_note("the database chooses the id when a row is added"),
            );
        }
        let Some(id_type) = id_type else {
            self.err(
                Diagnostic::error(field.ty.span, "the type of `id` must be a new type name")
                    .with_note(format!(
                        "write `id: {}Id`: the model declares that type",
                        decl.name.name
                    )),
            );
            return;
        };
        let name = self.typed.types[id_type.0 as usize].name.clone();
        let m = self.typed.res.type_module(model);
        match self.typed.res.scopes[m].own.get(&name).copied() {
            Some(Item::Type(t)) if t == id_type => {}
            Some(Item::Type(t)) => {
                let other = self.typed.types[t.0 as usize].span;
                let message = match self.typed.res.model_types.get(&t) {
                    Some(ModelRole::Id { .. }) => {
                        format!("the id type `{name}` already belongs to another model")
                    }
                    _ => format!("the id type `{name}` is already defined"),
                };
                self.err(
                    Diagnostic::error(field.ty.span, message)
                        .with_label(other, "first defined here")
                        .with_note("each model has an id type of its own"),
                );
            }
            _ => self.err(Diagnostic::error(
                field.ty.span,
                format!("the id type `{name}` is already defined"),
            )),
        }
    }

    /// The record fields of a model and its relationships.
    fn model_fields(&mut self, decl: &Decl) -> (RecordInfo, Vec<String>) {
        let mut info = RecordInfo::default();
        let mut relations: Vec<String> = Vec::new();
        let mut seen: HashMap<String, Span> = HashMap::new();
        for member in &decl.members {
            let f = match member {
                Member::Field(f) => f,
                Member::Decl(d) => {
                    self.err(
                        Diagnostic::error(d.name.span, "a model has no methods")
                            .with_note("write functions outside the model that take it"),
                    );
                    continue;
                }
                Member::Const(_) => continue,
            };
            let lowered = self.lower(&f.ty, false);
            let (ty, relation) = self.relation_type(&lowered);
            let name = if relation {
                relations.push(f.name.name.clone());
                format!("{}_id", f.name.name)
            } else {
                f.name.name.clone()
            };
            if let Some(&first) = seen.get(&name) {
                let message = if relation {
                    format!(
                        "`{}` is stored as `{name}`, which is already a field",
                        f.name.name
                    )
                } else if relations.iter().any(|r| format!("{r}_id") == name) {
                    let rel = name.trim_end_matches("_id");
                    format!("`{name}` is where the relationship `{rel}` is stored")
                } else {
                    format!("`{name}` is already declared in `{}`", decl.name.name)
                };
                self.err(
                    Diagnostic::error(f.name.span, message)
                        .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(name.clone(), f.name.span);
            // `id` is checked by `model_id_type_ok`.
            let is_id = f.name.name == "id";
            if !is_id && !self.storable(&ty) {
                self.err(
                    Diagnostic::error(
                        f.ty.span,
                        format!("`{lowered}` can't be stored in a column"),
                    )
                    .with_note(STORABLE),
                );
            }
            if let Some(default) = f.default.as_ref().filter(|_| !is_id) {
                // Any expression: `add` evaluates it each time a row is added
                // (`now()` is read once per insert).
                self.check(default, &ty, &Ctx::Annotation(f.ty.span));
            }
            info.fields.push(FieldInfo {
                name,
                span: f.name.span,
                ty,
                default: f.default.clone(),
                private: f.private.is_some(),
            });
        }
        (info, relations)
    }

    /// `t` with a model replaced by its id type, and whether it was one.
    fn relation_type(&mut self, t: &Type) -> (Type, bool) {
        match t {
            Type::Named(m, ..) => match self.model_id_of(*m) {
                Some(ty) => (ty, true),
                None => (t.clone(), false),
            },
            Type::Optional(inner) => match &**inner {
                Type::Named(m, ..) => match self.model_id_of(*m) {
                    Some(ty) => (Type::Optional(Box::new(ty)), true),
                    None => (t.clone(), false),
                },
                _ => (t.clone(), false),
            },
            _ => (t.clone(), false),
        }
    }

    /// The id type of model `m`, if `m` is one (`Type::Error` if it has none).
    fn model_id_of(&mut self, m: DefId) -> Option<Type> {
        let ModelRole::Model { id } = self.typed.res.model_types.get(&m)? else {
            return None;
        };
        Some(match id {
            Some(id) => self.named_type(*id),
            None => Type::Error,
        })
    }

    /// Whether a column can hold `t`.
    fn storable(&self, t: &Type) -> bool {
        match t {
            Type::Int
            | Type::Float
            | Type::Str
            | Type::Bool
            | Type::Date
            | Type::DateTime
            | Type::Error => true,
            Type::Optional(inner) => self.storable(inner),
            Type::Named(id, ..) => {
                self.typed.res.model_types.contains_key(id)
                    || matches!(
                        &self.typed.types[id.0 as usize].kind,
                        TypeKind::Enum(e) if e.variants.iter().all(|v| v.fields.is_empty())
                    )
            }
            _ => false,
        }
    }

    /// Whether `id` is a model (so rows come from sessions, not constructors).
    pub(crate) fn is_model_type(&self, id: DefId) -> bool {
        matches!(
            self.typed.res.model_types.get(&id),
            Some(ModelRole::Model { .. })
        )
    }

    /// Reading relationship `name` of model value `id` at `e`: its type, the
    /// target model (optional if the relationship is). `None` if `name` is
    /// not a relationship of `id`. Whether it is loaded is checked later.
    pub(crate) fn relation_read(&mut self, e: &Expr, name: &Ident, id: DefId) -> Option<Type> {
        let info = self.typed.models.get(&id)?;
        if !info.relations.contains(&name.name) {
            return None;
        }
        let stored = format!("{}_id", name.name);
        let ty = self
            .typed
            .record(id)
            .and_then(|r| r.fields.iter().find(|f| f.name == stored))
            .map(|f| f.ty.clone())?;
        let target = self.relation_target(&ty)?;
        self.typed
            .relation_reads
            .insert(e.span, (id, name.name.clone()));
        let row = self.named_type(target);
        Some(if ty.is_optional() {
            Type::Optional(Box::new(row))
        } else {
            row
        })
    }
}

/// The note on reading a relationship that isn't loaded: the id is there.
pub(crate) fn relation_id_note(name: &str) -> String {
    format!("the id is there: read `{name}_id`")
}

/// The `id` field of a model.
fn id_field(decl: &Decl) -> Option<&Field> {
    decl.members.iter().find_map(|m| match m {
        Member::Field(f) if f.name.name == "id" => Some(f),
        _ => None,
    })
}
