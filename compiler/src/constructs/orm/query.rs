//! The methods of `Query[T]`: `session.query(Model)` starts one, building
//! methods return a new query and running methods run it.
//!
//! | Building | Running |
//! |---|---|
//! | `where(cond)`, `load(paths...)`, `order_by(cols...)`, `limit(n)`, `offset(n)`, `select(col)` | `all`, `first`, `count`, `exists`, `update(field=value, ...)`, `delete` |
//!
//! Arguments may use columns (see `columns.rs`); each one is walked by
//! `sql.rs` to report what SQL can't express. After `select` the query is a
//! `Query[ColumnType]`: only `all`, `first`, `count`, `exists` and `in` work on
//! it. Each call is recorded as `CallKind::Query(op, model)`, with the model
//! missing after `select`.

use crate::constructs::orm::sql::SqlCx;
use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::{article, Checker, Ctx};
use crate::pipeline::sema::resolve::did_you_mean;
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::sema::types::{DefId, Type};

/// The methods of `Query` the compiler knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryOp {
    Where,
    Load,
    OrderBy,
    Limit,
    Offset,
    Select,
    All,
    First,
    Count,
    Exists,
    Update,
    Delete,
    Map,
}

const NAMES: [(&str, QueryOp); 13] = [
    ("where", QueryOp::Where),
    ("load", QueryOp::Load),
    ("order_by", QueryOp::OrderBy),
    ("limit", QueryOp::Limit),
    ("offset", QueryOp::Offset),
    ("select", QueryOp::Select),
    ("all", QueryOp::All),
    ("first", QueryOp::First),
    ("count", QueryOp::Count),
    ("exists", QueryOp::Exists),
    ("update", QueryOp::Update),
    ("delete", QueryOp::Delete),
    ("map", QueryOp::Map),
];

impl QueryOp {
    /// The operation a method name is, if it is one.
    pub fn from_name(name: &str) -> Option<QueryOp> {
        NAMES.iter().find(|(n, _)| *n == name).map(|(_, op)| *op)
    }

    /// The method's name.
    pub fn name(self) -> &'static str {
        NAMES.iter().find(|(_, o)| *o == self).expect("listed").0
    }

    /// Whether the method still works after `select`.
    fn after_select(self) -> bool {
        matches!(
            self,
            QueryOp::All | QueryOp::First | QueryOp::Count | QueryOp::Exists
        )
    }
}

impl Checker<'_> {
    /// `query.method(args)` on a `Query`.
    pub(crate) fn query_call(
        &mut self,
        call: &Expr,
        query: &Type,
        name: &Ident,
        args: &[Arg],
    ) -> Type {
        let Type::Named(_, _, targs) = query else {
            return Type::Error;
        };
        let row = targs[0].clone();
        let model = match &row {
            Type::Named(m, ..) if self.is_model_type(*m) => Some(*m),
            _ => None,
        };
        let Some(op) = QueryOp::from_name(&name.name) else {
            self.synth_query_args(args);
            let mut d = Diagnostic::error(
                name.span,
                format!("{} has no method `{}`", article(query), name.name),
            );
            if let Some(s) = did_you_mean(&name.name, NAMES.iter().map(|(n, _)| *n)) {
                d = d.with_note(format!("did you mean `{s}`?"));
            }
            self.err(d);
            return Type::Error;
        };
        let verb = op.name();
        if op == QueryOp::Map {
            return self.query_map(call, &row, model, args);
        }
        if model.is_none() && !op.after_select() {
            self.synth_query_args(args);
            self.err(
                Diagnostic::error(name.span, format!("`{verb}` can't follow `select`"))
                    .with_note("call `.select` last: only `all`, `first`, `count` and `exists` work on a selected query"),
            );
            return Type::Error;
        }
        self.typed
            .calls
            .insert(call.span, CallKind::Query(op, model));
        if op != QueryOp::Update {
            if let Some(a) = args.iter().find(|a| a.name.is_some()) {
                self.synth_query_args(args);
                self.err(Diagnostic::error(
                    a.span,
                    format!("`{verb}` takes no named arguments"),
                ));
                return Type::Error;
            }
        }
        let count_ok = match op {
            QueryOp::OrderBy | QueryOp::Load => !args.is_empty(),
            QueryOp::Update => true,
            QueryOp::Where | QueryOp::Limit | QueryOp::Offset | QueryOp::Select => args.len() == 1,
            _ => args.is_empty(),
        };
        if !count_ok {
            self.synth_query_args(args);
            let want = match op {
                QueryOp::OrderBy => "takes at least one column",
                QueryOp::Load => "takes at least one relationship",
                QueryOp::Where => "takes one condition",
                QueryOp::Limit | QueryOp::Offset => "takes one number",
                QueryOp::Select => "takes one column",
                _ => "takes no arguments",
            };
            self.err(Diagnostic::error(call.span, format!("`{verb}` {want}")));
            return Type::Error;
        }
        let model_row = model.map(|m| (m, row.clone()));
        let result = match op {
            QueryOp::All => Type::List(Box::new(row)),
            QueryOp::First => Type::Optional(Box::new(row)),
            QueryOp::Count | QueryOp::Delete => Type::Int,
            QueryOp::Exists => Type::Bool,
            _ => Type::Error,
        };
        let Some((model, _)) = model_row else {
            return result;
        };
        self.query_models.push(model);
        self.in_query += 1;
        let out = self.query_args(call, op, model, args);
        self.in_query -= 1;
        self.query_models.pop();
        match op {
            QueryOp::Where
            | QueryOp::Load
            | QueryOp::OrderBy
            | QueryOp::Limit
            | QueryOp::Offset => query.clone(),
            QueryOp::Select => out.map_or(Type::Error, |t| self.orm_type("Query", t)),
            QueryOp::Update => Type::Int,
            _ => result,
        }
    }

    /// `query.map(f)`: a `MappedQuery[Row, U]`, which has no methods.
    fn query_map(&mut self, call: &Expr, row: &Type, model: Option<DefId>, args: &[Arg]) -> Type {
        if args.len() != 1 || args[0].name.is_some() {
            self.synth_query_args(args);
            self.err(Diagnostic::error(call.span, "`map` takes one function"));
            return Type::Error;
        }
        let arg = &args[0].value;
        let Some((u, raises)) = self.callback("map", arg, vec![row.clone()], None, None) else {
            return Type::Error;
        };
        if !raises.iter().all(Type::is_error) {
            self.err(
                Diagnostic::error(arg.span, "`map` needs a function that doesn't raise").with_note(
                    "a mapped query runs the function on every row; handle the error inside it",
                ),
            );
            return Type::Error;
        }
        self.typed
            .calls
            .insert(call.span, CallKind::Query(QueryOp::Map, model));
        let Some(id) = (0..self.typed.types.len())
            .map(|i| DefId(i as u32))
            .find(|&id| self.is_orm_type(id, "MappedQuery"))
        else {
            return Type::Error;
        };
        Type::Named(id, "MappedQuery".into(), vec![row.clone(), u])
    }

    /// A method called on a `MappedQuery`: there are none.
    pub(crate) fn mapped_query_call(&mut self, query: &Type, name: &Ident, args: &[Arg]) -> Type {
        self.synth_query_args(args);
        self.err(
            Diagnostic::error(
                name.span,
                format!("{} has no method `{}`", article(query), name.name),
            )
            .with_note("a mapped query can only be returned from a `listing`"),
        );
        Type::Error
    }

    /// Check the arguments of a method on a query of `model`. For `select`,
    /// the type of the column.
    fn query_args(&mut self, call: &Expr, op: QueryOp, model: DefId, args: &[Arg]) -> Option<Type> {
        let verb = op.name();
        let mut selected: Option<Type> = None;
        match op {
            QueryOp::Where => {
                let t = self.synth(&args[0].value);
                if !t.is_error() && t != Type::Bool {
                    self.err(
                        Diagnostic::error(
                            args[0].value.span,
                            format!("`where` needs a condition, found {}", article(&t)),
                        )
                        .with_primary_label(format!("this is `{t}`")),
                    );
                }
                self.sql_walk(model, &args[0].value);
            }
            QueryOp::Load => {
                let loads: Vec<_> = args
                    .iter()
                    .filter_map(|a| self.load_path(model, &a.value))
                    .collect();
                self.typed.loads.insert(call.span, loads);
            }
            QueryOp::OrderBy => {
                for a in args {
                    let t = self.synth(&a.value);
                    let sql_cx_uses = self.sql_uses_column(model, &a.value);
                    if !sql_cx_uses {
                        if !t.is_error() {
                            self.err(
                                Diagnostic::error(a.value.span, "`order_by` needs a column")
                                    .with_note(
                                        "write a column of the model, as in `Post.posted_at.desc`",
                                    ),
                            );
                        }
                        continue;
                    }
                    self.sql_walk(model, &a.value);
                }
            }
            QueryOp::Limit | QueryOp::Offset => {
                let t = self.synth(&args[0].value);
                if !t.is_error() && t != Type::Int {
                    self.err(
                        Diagnostic::error(
                            args[0].value.span,
                            format!("`{verb}` needs an `int`, found {}", article(&t)),
                        )
                        .with_primary_label(format!("this is `{t}`")),
                    );
                }
                if self.sql_uses_column(model, &args[0].value) {
                    self.err(Diagnostic::error(
                        args[0].value.span,
                        format!("`{verb}` can't use a column"),
                    ));
                }
            }
            QueryOp::Select => {
                let t = self.synth(&args[0].value);
                if !self.sql_uses_column(model, &args[0].value) {
                    if !t.is_error() {
                        self.err(
                            Diagnostic::error(args[0].value.span, "`select` needs a column")
                                .with_note(
                                    "write a column of the model, as in `Follow.followee_id`",
                                ),
                        );
                    }
                } else if matches!(&t, Type::Named(id, ..) if self.is_orm_type(*id, "Desc")) {
                    self.err(Diagnostic::error(
                        args[0].value.span,
                        "`select` takes a column, not an ordering",
                    ));
                } else {
                    self.sql_walk(model, &args[0].value);
                    if !t.is_error() {
                        selected = Some(t);
                    }
                }
            }
            QueryOp::Update => self.update_args(call, model, args),
            _ => {}
        }
        selected
    }

    /// Check arguments of a method that is itself in error: columns are still
    /// allowed in them.
    fn synth_query_args(&mut self, args: &[Arg]) {
        self.in_query += 1;
        self.synth_args(args);
        self.in_query -= 1;
    }

    /// `update(field=value, ...)`.
    fn update_args(&mut self, call: &Expr, model: DefId, args: &[Arg]) {
        let mname = self.typed.types[model.0 as usize].name.clone();
        let usage =
            "`update` takes the fields to change, as in `q.update(like_count=Post.like_count + 1)`";
        let relations = self
            .typed
            .models
            .get(&model)
            .map(|m| m.relations.clone())
            .unwrap_or_default();
        let Some(record) = self.typed.record(model).cloned() else {
            self.synth_args(args);
            return;
        };
        if args.is_empty() {
            self.err(
                Diagnostic::error(call.span, "`update` has nothing to change").with_note(usage),
            );
        }
        for a in args {
            let Some(kw) = &a.name else {
                self.synth_with(&a.value, Type::Error);
                self.err(
                    Diagnostic::error(a.span, "`update` takes fields written `name=value`")
                        .with_note(usage),
                );
                continue;
            };
            if kw.name == "id" {
                self.synth_with(&a.value, Type::Error);
                self.err(
                    Diagnostic::error(kw.span, "`id` can't be changed")
                        .with_note("an id never changes"),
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
            } else if let Some(f) = record.fields.iter().find(|f| f.name == kw.name) {
                let ctx = Ctx::Field {
                    record: &mname,
                    field: f,
                };
                self.check(&a.value, &f.ty, &ctx);
                self.sql_walk(model, &a.value);
                self.update_joined(model, &mname, &a.value);
            } else {
                self.synth_with(&a.value, Type::Error);
                self.err(
                    Diagnostic::error(kw.span, format!("`{mname}` has no column `{}`", kw.name))
                        .with_label(
                            self.typed.types[model.0 as usize].span,
                            format!("`{mname}` is declared here"),
                        ),
                );
            }
        }
    }

    /// An `update` value can't reach through a relationship: the statement
    /// has no join to read it from.
    fn update_joined(&mut self, model: DefId, mname: &str, value: &Expr) {
        let mut spans: Vec<_> = self
            .typed
            .columns
            .iter()
            .filter(|(sp, c)| {
                c.model == model
                    && !c.path.is_empty()
                    && sp.file == value.span.file
                    && sp.start >= value.span.start
                    && sp.end <= value.span.end
            })
            .map(|(sp, _)| *sp)
            .collect();
        spans.sort_by_key(|sp| sp.start);
        for sp in spans {
            let text = self.short_span(sp);
            self.err(
                Diagnostic::error(
                    sp,
                    format!("`update` values can only use `{mname}`'s own columns"),
                )
                .with_primary_label(format!("`{text}` is reached through a relationship")),
            );
        }
    }

    /// Whether `e` uses a column.
    fn sql_uses_column(&self, model: DefId, e: &Expr) -> bool {
        let snippet = |_| String::new();
        SqlCx {
            typed: &self.typed,
            model,
            enclosing: &[],
            snippet: &snippet,
        }
        .uses_column(e)
    }

    /// Walk `e` for the errors of an expression that becomes SQL.
    fn sql_walk(&mut self, model: DefId, e: &Expr) {
        let snippet = |s| self.short_span(s);
        let enclosing = &self.query_models[..self.query_models.len().saturating_sub(1)];
        let cx = SqlCx {
            typed: &self.typed,
            model,
            enclosing,
            snippet: &snippet,
        };
        let mut errs: Vec<Diagnostic> = Vec::new();
        let _ = cx.classify(e, &mut errs);
        for d in errs {
            self.err(d);
        }
    }

    /// The source text of `span`, or `...` if it is long.
    fn short_span(&self, span: crate::driver::span::Span) -> String {
        let s = self.snippet(span);
        if s.chars().count() <= 40 && !s.contains('\n') {
            s.to_string()
        } else {
            "...".to_string()
        }
    }
}
