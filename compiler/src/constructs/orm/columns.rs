//! Column references in queries: `Post.text`, `Post.author.name` (through a
//! relationship) and `Post.posted_at.desc` (an ordering).
//!
//! A column reference is a model's name followed by field names, so it looks
//! like a field read on a type. It is only meaningful inside the arguments of
//! a query method (`session.query(Post).where(Post.text == "hi")`), where it
//! stands for the column in SQL; anywhere else it is an error. A reference
//! has the type of the column. A trailing `.desc` makes it a `Desc[T]`, which
//! only `order_by` accepts. Reaching a column through an optional relationship
//! makes its type optional, because the join is a `LEFT JOIN`.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::{article, Checker};
use crate::pipeline::sema::resolve::{ModelRole, Res};
use crate::pipeline::sema::types::{DefId, Type};

/// One checked column reference, kept in `Typed::columns`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnRef {
    /// The model the reference starts from (`Post`).
    pub model: DefId,
    /// The relationships crossed, as declared (`["author"]` for
    /// `Post.author.name`).
    pub path: Vec<String>,
    /// The field of the model the path ends on, as declared (`name`). For a
    /// relationship it is the relationship's own name (`Post.author`), which
    /// stands for its id column.
    pub field: String,
    /// Ends in `.desc`.
    pub desc: bool,
    /// The span of each name after the model: the path, the field, then
    /// `desc` if there is one. Hover and navigation use them.
    pub spans: Vec<Span>,
}

impl Checker<'_> {
    /// Whether `id` is the record `name` of the shipped `orm` module.
    pub(crate) fn is_orm_type(&self, id: DefId, name: &str) -> bool {
        let module = &self.typed.res.modules[self.typed.res.type_module(id)];
        module.library
            && module.name == "legacy_orm"
            && self.typed.types[id.0 as usize].name == name
    }

    /// `Query` and `Desc`: records nobody builds or reads directly.
    pub(crate) fn is_orm_hidden(&self, id: DefId) -> bool {
        self.is_orm_type(id, "Query")
            || self.is_orm_type(id, "MappedQuery")
            || self.is_orm_type(id, "Desc")
    }

    /// The `orm` record `name` applied to `arg`.
    pub(crate) fn orm_type(&self, name: &str, arg: Type) -> Type {
        let id = (0..self.typed.types.len())
            .map(|i| DefId(i as u32))
            .find(|&id| self.is_orm_type(id, name));
        match id {
            Some(id) => Type::Named(id, name.into(), vec![arg]),
            None => Type::Error,
        }
    }

    /// `Query[Model]`.
    pub(crate) fn query_type(&mut self, model: DefId) -> Type {
        let row = self.named_type(model);
        self.orm_type("Query", row)
    }

    /// The model a relationship field of type `t` (an id type, maybe
    /// optional) points to.
    pub(crate) fn relation_target(&self, t: &Type) -> Option<DefId> {
        match t.without_none() {
            Type::Named(id, ..) => match self.typed.res.model_types.get(id) {
                Some(ModelRole::Id { model }) => Some(*model),
                _ => None,
            },
            _ => None,
        }
    }

    /// `e`, if it is a column reference: its type (`Type::Error` after an
    /// error). `None` if `e` isn't a model's name followed by fields.
    pub(crate) fn column_ref(&mut self, e: &Expr) -> Option<Type> {
        let (model, names) = self.column_head(e)?;
        let found = self.column_walk(model, &names, false);
        let Some((col, ty)) = found else {
            return Some(Type::Error);
        };
        if self.in_query == 0 {
            let text = self.short(e, "this");
            self.err(
                Diagnostic::error(
                    e.span,
                    format!("`{text}` is a column; columns can only be used inside query methods"),
                )
                .with_note("write it in a query: `session.query(Post).where(Post.text == ...)`"),
            );
            return Some(Type::Error);
        }
        self.typed.columns.insert(e.span, col);
        Some(ty)
    }

    /// An argument of `.load`: a path of relationships from the query's
    /// `model`, as in `Post.author.team`. `None` after reporting an error.
    pub(crate) fn load_path(&mut self, model: DefId, e: &Expr) -> Option<ColumnRef> {
        let head = self.column_head(e);
        let Some((root, names)) = head.filter(|(root, _)| *root == model) else {
            let mname = self.typed.types[model.0 as usize].name.clone();
            self.err(
                Diagnostic::error(e.span, "`load` needs a relationship").with_note(format!(
                    "write a relationship of the model, as in `{mname}.author`"
                )),
            );
            return None;
        };
        let (col, _) = self.column_walk(root, &names, true)?;
        self.typed.columns.insert(e.span, col.clone());
        Some(col)
    }

    /// The model `e` starts from and the names after it, if `e` is a
    /// model's name followed by fields.
    fn column_head<'a>(&mut self, e: &'a Expr) -> Option<(DefId, Vec<&'a Ident>)> {
        let mut names: Vec<&Ident> = Vec::new();
        let mut root = e;
        while let ExprKind::Field { base, name } = &root.kind {
            names.push(name);
            root = base;
        }
        names.reverse();
        let ExprKind::Name(_) = &root.kind else {
            return None;
        };
        let Some(&Res::Type(model)) = self.typed.res.uses.get(&root.span) else {
            return None;
        };
        if !self.is_model_type(model) {
            return None;
        }
        self.typed.expr_types.insert(root.span, Type::Error);
        Some((model, names))
    }

    /// Follow `names` from `model`: the reference and its type, or `None`
    /// after reporting what is wrong with it.
    ///
    /// With `relation` the path must end on a relationship (for `.load`).
    fn column_walk(
        &mut self,
        model: DefId,
        names: &[&Ident],
        relation_only: bool,
    ) -> Option<(ColumnRef, Type)> {
        let mut cur = model;
        let mut path: Vec<String> = Vec::new();
        let mut optional = false;
        for (i, name) in names.iter().enumerate() {
            let last = i + 1 == names.len();
            let n = name.name.as_str();
            let relation = self
                .typed
                .models
                .get(&cur)
                .is_some_and(|m| m.relations.iter().any(|r| r == n));
            let stored = if relation {
                format!("{n}_id")
            } else {
                n.to_string()
            };
            let field = self
                .typed
                .record(cur)
                .and_then(|r| r.fields.iter().find(|f| f.name == stored))
                .map(|f| f.ty.clone());
            let Some(ty) = field else {
                let mname = self.typed.types[cur.0 as usize].name.clone();
                self.err(
                    Diagnostic::error(name.span, format!("`{mname}` has no column `{n}`"))
                        .with_label(
                            self.typed.types[cur.0 as usize].span,
                            format!("`{mname}` is declared here"),
                        ),
                );
                return None;
            };
            let next = if relation {
                self.relation_target(&ty)
            } else {
                None
            };
            // A column, followed by `.desc` and nothing else.
            let desc = next.is_none()
                && !relation_only
                && names.len() == i + 2
                && names[i + 1].name == "desc"
                && !self.has_field(cur, "desc");
            if relation_only && last && next.is_none() {
                let text = names_text(&self.typed.types[model.0 as usize].name, names);
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!("`{text}` is a column; `.load` takes relationships"),
                    )
                    .with_note("a relationship is a field whose type is another model"),
                );
                return None;
            }
            if last || desc {
                let ty = if optional && !ty.is_optional() {
                    Type::Optional(Box::new(ty))
                } else {
                    ty
                };
                let col = ColumnRef {
                    model,
                    path,
                    field: n.to_string(),
                    desc,
                    spans: names[..=i + usize::from(desc)]
                        .iter()
                        .map(|n| n.span)
                        .collect(),
                };
                let ty = if desc { self.orm_type("Desc", ty) } else { ty };
                return Some((col, ty));
            }
            let Some(next) = next else {
                let mname = self.typed.types[cur.0 as usize].name.clone();
                self.err(
                    Diagnostic::error(
                        names[i + 1].span,
                        format!(
                            "`{mname}.{n}` is {}, which has no column `{}`",
                            article(&ty),
                            names[i + 1].name
                        ),
                    )
                    .with_note("only a relationship leads on to the columns of another model"),
                );
                return None;
            };
            optional |= ty.is_optional();
            path.push(n.to_string());
            cur = next;
        }
        None
    }

    /// Whether model `id` has a field (as stored) called `name`.
    fn has_field(&self, id: DefId, name: &str) -> bool {
        self.typed
            .record(id)
            .is_some_and(|r| r.fields.iter().any(|f| f.name == name))
    }
}

/// `Post.author.team`, from the model's name and the names after it.
fn names_text(model: &str, names: &[&Ident]) -> String {
    let rest: Vec<&str> = names.iter().map(|n| n.name.as_str()).collect();
    format!("{model}.{}", rest.join("."))
}
