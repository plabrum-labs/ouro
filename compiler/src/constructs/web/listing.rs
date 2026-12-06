//! `impl Checker` for what a `listing` body returns: a `list[I]`, a
//! `Query[I]`, or a `MappedQuery[M, I]` (from `q.map(f)`).

use crate::constructs::orm::columns::ColumnRef;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::{Decl, Expr, ExprKind};
use crate::pipeline::sema::checker::{Checker, Ctx};
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{DefId, Type};

/// One column of a `sort=`, `search=` or `filters=` list that passed the
/// shared checks.
pub(super) struct PickedColumn {
    pub(super) col: ColumnRef,
    /// The column's type, without `.desc`.
    pub(super) ty: Type,
    /// The column as written in the list.
    pub(super) span: Span,
}

/// Where a listing gets its rows when its body returns a query.
#[derive(Clone, Debug, PartialEq)]
pub struct ListingSource {
    /// The model the query reads.
    pub model: DefId,
    /// The listing's item type (`I` in `-> list[I]`).
    pub item: Type,
    /// The query went through `.map(f)`.
    pub mapped: bool,
}

/// What the checker has seen so far in the body of the listing it is checking.
pub(crate) struct ListingRet {
    pub(crate) func: FuncId,
    /// The first `return` that gave a list (`model` is `None`) or a query.
    first: Option<FirstReturn>,
}

struct FirstReturn {
    span: Span,
    model: Option<DefId>,
    mapped: bool,
}

impl ListingRet {
    pub(crate) fn new(func: FuncId) -> ListingRet {
        ListingRet { func, first: None }
    }
}

impl Checker<'_> {
    /// Whether the function being checked is a listing.
    pub(crate) fn in_listing(&self) -> bool {
        self.listing_ret
            .as_ref()
            .is_some_and(|l| Some(l.func) == self.cur_fn)
    }

    /// `return e` in a listing declared `-> ret`.
    pub(crate) fn listing_return(&mut self, e: &Expr, ret: &Type) {
        let Type::List(item) = ret else {
            self.check(e, ret, &Ctx::Return);
            return;
        };
        // List literals and comprehensions take their element type from `ret`.
        if let Some(t) = self.check_container(e, ret, &Ctx::Return) {
            self.typed.expr_types.insert(e.span, t.clone());
            self.note_listing_return(e.span, None, false);
            self.expect(e, &t, ret, &Ctx::Return);
            return;
        }
        self.hint = Some(ret.clone());
        let found = self.synth(e);
        self.hint = None;
        let Some((row, mapped_to)) = self.query_shape(&found) else {
            if matches!(found, Type::List(_)) {
                self.note_listing_return(e.span, None, false);
            }
            self.expect(e, &found, ret, &Ctx::Return);
            return;
        };
        let model = match &row {
            Type::Named(id, ..) if self.is_model_type(*id) => *id,
            _ => {
                if !row.is_error() {
                    self.err(
                        Diagnostic::error(e.span, "a listing can't return a query after `select`")
                            .with_primary_label(format!("this is `{found}`"))
                            .with_note(
                                "a listing needs whole rows of a model, so it can sort them; drop the `select`",
                            ),
                    );
                }
                return;
            }
        };
        let (item_ok, mapped) = match &mapped_to {
            Some(u) => (u == &**item, true),
            None => (row == **item, false),
        };
        if !item_ok {
            if let Some(u) = mapped_to {
                self.err(
                    Diagnostic::error(
                        e.span,
                        format!("this listing returns `list[{item}]`, but the map gives `{u}`"),
                    )
                    .with_primary_label(format!("this is `{found}`"))
                    .with_note(format!("make the function return `{item}`")),
                );
            } else {
                self.expect(e, &found, ret, &Ctx::Return);
            }
            return;
        }
        if self.note_listing_return(e.span, Some(model), mapped) {
            if let Some(f) = self.cur_fn {
                self.typed
                    .listing_sources
                    .entry(f)
                    .or_insert(ListingSource {
                        model,
                        item: (**item).clone(),
                        mapped,
                    });
            }
        }
    }

    /// The row type of a `Query[T]` or `MappedQuery[T, U]` (with `U`).
    fn query_shape(&self, t: &Type) -> Option<(Type, Option<Type>)> {
        let Type::Named(id, _, args) = t else {
            return None;
        };
        if self.is_orm_type(*id, "Query") {
            return Some((args.first()?.clone(), None));
        }
        if self.is_orm_type(*id, "MappedQuery") {
            return Some((args.first()?.clone(), Some(args.get(1)?.clone())));
        }
        None
    }

    /// Record a return of a list (`model` `None`) or a query. Reports a mix
    /// with an earlier return and returns whether this one is consistent.
    fn note_listing_return(&mut self, span: Span, model: Option<DefId>, mapped: bool) -> bool {
        let Some(state) = &mut self.listing_ret else {
            return false;
        };
        let Some(first) = &state.first else {
            state.first = Some(FirstReturn {
                span,
                model,
                mapped,
            });
            return true;
        };
        if first.model == model && (model.is_none() || first.mapped == mapped) {
            return false;
        }
        let first_span = first.span;
        let why = match (first.model, model) {
            (Some(_), Some(_)) if first.mapped != mapped => {
                "some returns map the query and others don't"
            }
            (Some(_), Some(_)) => "these queries read different models",
            _ => "one returns a list and another returns a query",
        };
        self.err(
            Diagnostic::error(span, format!("a listing's returns must agree: {why}"))
                .with_label(first_span, "the first return is here")
                .with_note("return a list everywhere, or a query of one model everywhere"),
        );
        false
    }
}

impl Checker<'_> {
    /// The `sort=` setting of listing `id`, checked once its body is, so the
    /// model it sorts is known. The columns go to `Typed::listing_sorts`.
    pub(crate) fn listing_sort(&mut self, id: FuncId, decl: &Decl) {
        if let Some(cols) = self.listing_columns(id, decl, "sort") {
            let cols = cols.into_iter().map(|p| p.col).collect();
            self.typed.listing_sorts.insert(id, cols);
        }
    }

    /// The `search=` setting of listing `id`: string columns only, no `.desc`.
    /// The columns go to `Typed::listing_searches`.
    pub(crate) fn listing_search(&mut self, id: FuncId, decl: &Decl) {
        if let Some(cols) = self.listing_columns(id, decl, "search") {
            let cols = cols.into_iter().map(|p| p.col).collect();
            self.typed.listing_searches.insert(id, cols);
        }
    }

    /// The column list of the `sort=`, `search=` or `filters=` setting
    /// (`setting`) of listing `id`, or `None` when there is none or it is not
    /// usable.
    pub(super) fn listing_columns(
        &mut self,
        id: FuncId,
        decl: &Decl,
        setting: &str,
    ) -> Option<Vec<PickedColumn>> {
        let search = setting == "search";
        let filters = setting == "filters";
        let state = self.listing_ret.as_ref().filter(|l| l.func == id)?;
        let returned = state.first.is_some();
        let list = decl
            .params
            .iter()
            .flatten()
            .find(|p| p.name.name == setting)
            .and_then(|p| p.default.as_ref())?;
        let ExprKind::List(items) = &list.kind else {
            self.err(
                Diagnostic::error(list.span, format!("`{setting}=` must be a list of columns"))
                    .with_note(if search {
                        "write the string columns of the listed model, as in `search=[Post.title, Post.author.handle]`"
                    } else if filters {
                        "write the columns of the listed model, as in `filters=[Post.posted_at, Post.author.handle]`"
                    } else {
                        "write the columns of the listed model, as in `sort=[Post.posted_at.desc, Post.author.handle]`"
                    }),
            );
            return None;
        };
        let Some(source) = self.typed.listing_sources.get(&id).cloned() else {
            if returned {
                self.err(
                    Diagnostic::error(list.span, format!("`{setting}=` needs a listing that returns a query"))
                        .with_primary_label("this listing returns a plain list")
                        .with_note(format!("return `session.query(...)` (maybe with `.map(...)`), so the {} runs in SQL", if search { "search" } else if filters { "filter" } else { "sort" })),
                );
            }
            return None;
        };
        let mut seen: Vec<ColumnRef> = Vec::new();
        let mut cols: Vec<PickedColumn> = Vec::new();
        self.query_models.push(source.model);
        self.in_query += 1;
        for item in items {
            let t = self.synth(item);
            if t.is_error() {
                continue;
            }
            let Some(col) = self.typed.columns.get(&item.span).cloned() else {
                self.err(
                    Diagnostic::error(item.span, format!("`{setting}=` needs a column"))
                        .with_note("write a column of the model, as in `Post.posted_at.desc`"),
                );
                continue;
            };
            let model_name = self.typed.types[source.model.0 as usize].name.clone();
            if col.model != source.model {
                let other = self.typed.types[col.model.0 as usize].name.clone();
                self.err(
                    Diagnostic::error(
                        item.span,
                        format!("this listing {} `{model_name}` rows, not `{other}`", if search { "searches" } else if filters { "filters" } else { "sorts" }),
                    )
                    .with_note(format!("write columns of `{model_name}`, or reach `{other}` through a relationship")),
                );
                continue;
            }
            let inner = match &t {
                Type::Named(id, _, args) if self.is_orm_type(*id, "Desc") => {
                    args.first().cloned().unwrap_or(Type::Error)
                }
                _ => t.clone(),
            };
            // An id column (`Post.id`, `Post.author_id`) is a column to filter
            // by; only the relationship itself (`Post.author`) is not.
            let is_relation = if filters {
                self.ends_on_relation(&col)
            } else {
                self.relation_target(&inner).is_some()
            };
            if is_relation {
                self.err(
                    Diagnostic::error(
                        item.span,
                        format!("`{setting}=` needs a column, not a relationship"),
                    )
                    .with_note(if search {
                        "search a column of the related model, as in `Post.author.handle`"
                    } else if filters {
                        "filter by a column of the related model, as in `Post.author.handle`"
                    } else {
                        "sort by a column of the related model, as in `Post.author.handle`"
                    }),
                );
                continue;
            }
            if (search || filters)
                && matches!(&t, Type::Named(id, _, _) if self.is_orm_type(*id, "Desc"))
            {
                self.err(
                    Diagnostic::error(item.span, format!("`{setting}=` columns have no direction"))
                        .with_note(if search {
                            "drop the `.desc`; matches are ranked by how many columns match"
                        } else {
                            "drop the `.desc`; a request's `sort` sets the direction"
                        }),
                );
                continue;
            }
            if search
                && !matches!(&inner, Type::Str)
                && !matches!(&inner, Type::Optional(b) if **b == Type::Str)
            {
                self.err(
                    Diagnostic::error(item.span, "`search=` needs a `str` column")
                        .with_primary_label(format!("this column is `{inner}`"))
                        .with_note("search `str` or `str | None` columns"),
                );
                continue;
            }
            let same = |c: &ColumnRef| c.path == col.path && c.field == col.field;
            if seen.iter().any(same) {
                self.err(Diagnostic::error(
                    item.span,
                    format!("this column is already in `{setting}=`"),
                ));
                continue;
            }
            seen.push(col.clone());
            cols.push(PickedColumn {
                col,
                ty: inner,
                span: item.span,
            });
        }
        self.in_query -= 1;
        self.query_models.pop();
        Some(cols)
    }
}

impl Checker<'_> {
    /// Whether the last field of `col` is a relationship of its model.
    fn ends_on_relation(&self, col: &ColumnRef) -> bool {
        let mut cur = col.model;
        for f in &col.path {
            let stored = format!("{f}_id");
            let next = self
                .typed
                .record(cur)
                .and_then(|r| r.fields.iter().find(|x| x.name == stored))
                .and_then(|x| self.relation_target(&x.ty));
            match next {
                Some(m) => cur = m,
                None => return false,
            }
        }
        self.typed
            .models
            .get(&cur)
            .is_some_and(|m| m.relations.contains(&col.field))
    }
}
