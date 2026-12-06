//! `session.add(Model, field=...)`, `session.update(row, field=...)` and
//! `session.delete(row)`: compiler-known methods of the `Session` record of the
//! shipped `orm` module. `add` and `update` check their fields like a
//! constructor (by the lowered names, so `author_id=` and not `author=`).

use std::collections::HashSet;

use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::{article, strip_parens, Checker};
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::typed::{CallKind, Typed};
use crate::pipeline::sema::types::{DefId, Type};

/// The methods of `Session` the compiler knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionOp {
    Add,
    Update,
    Delete,
    Query,
}

impl SessionOp {
    /// The operation a method name is, if it is one.
    pub fn from_name(name: &str) -> Option<SessionOp> {
        match name {
            "add" => Some(SessionOp::Add),
            "update" => Some(SessionOp::Update),
            "delete" => Some(SessionOp::Delete),
            "query" => Some(SessionOp::Query),
            _ => None,
        }
    }
}

/// Whether `t` is the `Session` record of the shipped `orm` module. It needs
/// `typed` to tell that `Session` from a user's type of the same name.
pub(crate) fn is_session_type(typed: &Typed, t: &Type) -> bool {
    let Type::Named(id, ..) = t else { return false };
    let module = &typed.res.modules[typed.res.type_module(*id)];
    module.library && module.name == "orm" && typed.types[id.0 as usize].name == "Session"
}

impl Checker<'_> {
    /// Whether `id` is the `Session` of the shipped `orm` module.
    pub(crate) fn is_orm_session(&self, id: DefId) -> bool {
        let module = &self.typed.res.modules[self.typed.res.type_module(id)];
        module.library && module.name == "orm" && self.typed.types[id.0 as usize].name == "Session"
    }

    /// `session.<op>(args)`.
    pub(crate) fn session_call(&mut self, call: &Expr, op: SessionOp, args: &[Arg]) -> Type {
        let verb = match op {
            SessionOp::Add => "add",
            SessionOp::Update => "update",
            SessionOp::Delete => "delete",
            SessionOp::Query => "query",
        };
        let usage = match op {
            SessionOp::Add => "`add` takes a model and its fields, as in `session.add(User, name=\"Ann\")`",
            SessionOp::Update => "`update` takes a row and the fields to change, as in `session.update(user, name=\"Bo\")`",
            SessionOp::Delete => "`delete` takes a row, as in `session.delete(user)`",
            SessionOp::Query => "`query` takes a model, as in `session.query(User)`",
        };
        let Some(first) = args.first().filter(|a| a.name.is_none()) else {
            self.synth_args(args);
            self.err(Diagnostic::error(call.span, usage));
            return Type::Error;
        };
        let rest = &args[1..];
        // The model: a name for `add`, a row for the others.
        let (model, row_type) = if matches!(op, SessionOp::Add | SessionOp::Query) {
            match self.model_named(&first.value) {
                Some(m) => (m, self.named_type(m)),
                None => {
                    self.synth_with(&first.value, Type::Error);
                    self.synth_args(rest);
                    self.err(
                        Diagnostic::error(
                            first.value.span,
                            format!("`{verb}` needs a model as its first argument"),
                        )
                        .with_note(usage),
                    );
                    return Type::Error;
                }
            }
        } else {
            let bt = self.synth(&first.value);
            match &bt {
                Type::Error => {
                    self.synth_args(rest);
                    return Type::Error;
                }
                Type::Named(m, ..) if self.is_model_type(*m) => (*m, bt.clone()),
                _ => {
                    self.synth_args(rest);
                    self.err(
                        Diagnostic::error(
                            first.value.span,
                            format!("`{verb}` works on rows of a model, not on {}", article(&bt)),
                        )
                        .with_primary_label(format!("this is `{bt}`")),
                    );
                    return Type::Error;
                }
            }
        };
        self.typed
            .calls
            .insert(call.span, CallKind::Session(op, model));
        if op == SessionOp::Query {
            self.synth_args(rest);
            if !rest.is_empty() {
                self.err(
                    Diagnostic::error(rest[0].span, "`query` takes only the model")
                        .with_note(usage),
                );
            }
            return self.query_type(model);
        }
        if op == SessionOp::Delete {
            self.synth_args(rest);
            if !rest.is_empty() {
                self.err(
                    Diagnostic::error(rest[0].span, "`delete` takes only the row").with_note(usage),
                );
            }
            return Type::None;
        }
        self.session_fields(call, op, model, rest);
        row_type
    }

    /// The model that `e` names, if it is a plain name of one.
    pub(crate) fn model_named(&self, e: &Expr) -> Option<DefId> {
        let e = strip_parens(e);
        let ExprKind::Name(_) = &e.kind else {
            return None;
        };
        match self.typed.res.uses.get(&e.span) {
            Some(Res::Type(id)) if self.is_model_type(*id) => Some(*id),
            _ => None,
        }
    }

    /// The fields given to `add` or `update`.
    fn session_fields(&mut self, call: &Expr, op: SessionOp, model: DefId, args: &[Arg]) {
        let mname = self.typed.types[model.0 as usize].name.clone();
        let relations = self
            .typed
            .models
            .get(&model)
            .map(|m| m.relations.clone())
            .unwrap_or_default();
        let mut given: Vec<Arg> = Vec::new();
        let mut names: HashSet<String> = HashSet::new();
        for a in args {
            let Some(kw) = &a.name else {
                given.push(a.clone());
                continue;
            };
            if kw.name == "id" {
                self.synth_with(&a.value, Type::Error);
                self.err(
                    Diagnostic::error(kw.span, "`id` can't be set")
                        .with_note("the database chooses the id, and an id never changes"),
                );
            } else if relations.contains(&kw.name) {
                self.synth_with(&a.value, Type::Error);
                self.err(
                    Diagnostic::error(
                        kw.span,
                        format!("`{}` is a relationship and can't be set directly", kw.name),
                    )
                    .with_note(format!("set it by id: `{0}_id=`", kw.name)),
                );
            } else {
                names.insert(kw.name.clone());
                given.push(a.clone());
            }
        }
        let Some(record) = self.typed.record(model).cloned() else {
            return;
        };
        self.record_args(call, model, &mname, &record, &given, false, &mut None);
        if op == SessionOp::Update {
            if args.is_empty() {
                self.err(
                    Diagnostic::error(call.span, "`update` has nothing to change")
                        .with_note("give at least one field: `session.update(row, name=...)`"),
                );
            }
            return;
        }
        let missing: Vec<&str> = record
            .fields
            .iter()
            .filter(|f| f.name != "id" && f.default.is_none() && !names.contains(&f.name))
            .map(|f| f.name.as_str())
            .collect();
        // Mistakes in the arguments already reported would only repeat here.
        if missing.is_empty() || args.len() != given.len() {
            return;
        }
        let list = missing
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut d = Diagnostic::error(call.span, format!("`add` is missing {list} for `{mname}`"));
        for f in record
            .fields
            .iter()
            .filter(|f| missing.contains(&f.name.as_str()))
        {
            d = d.with_label(f.span, format!("`{}` has no default", f.name));
        }
        self.err(d.with_note("every field without a default must be given"));
    }
}
