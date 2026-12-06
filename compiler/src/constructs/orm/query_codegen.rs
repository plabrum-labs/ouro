//! `impl Gen` for query methods: `session.query(Model)`, the building methods
//! and the running methods.
//!
//! A query is the runtime's `ouro_rt::orm::Query<T>`. A condition is
//! re-classified with [`SqlCx::classify`] (the checker ran the same walk for
//! its errors) and the [`Sql`] tree becomes Rust that builds a `Frag`: SQL
//! text fixed at compile time with the values of the program as `?`
//! parameters, in order of appearance.
//!
//! A part of a condition that uses no column is ordinary Ouro, evaluated once
//! and sent as a parameter. Inside `and`/`or` a column-free side decides at
//! run time with an `if`, so a dropped clause is `1` or `0`, and the right
//! side of `or` sits in the `else` branch so that narrowing like
//! `author is None or Post.author_id == author` holds in Rust too.
//!
//! **Joins.** A column reached through relationships needs one join per hop,
//! added by the method that uses it. A hop's alias is the alias of where it
//! starts plus the relationship: `posts_author`, then `posts_author_team`.
//! The join is a `LEFT JOIN` if that hop or an earlier one is optional. The
//! runtime adds a join once per alias.
//!
//! **After `select`** the query is a `Query[ColumnType]`; its rows have one
//! value. `in` with a query embeds it as a subquery.

use crate::constructs::orm::codegen::VALUE;
use crate::constructs::orm::columns::ColumnRef;
use crate::constructs::orm::query::QueryOp;
use crate::constructs::orm::sql::{Sql, SqlCx, TextTest};
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::ModelRole;
use crate::pipeline::sema::types::{DefId, Type};

struct Hop {
    field: String,
    /// Position of the relationship's id among the model's fields.
    order: usize,
    table: String,
    alias: String,
    on: String,
    left: bool,
    columns: Vec<String>,
}

/// Every column reference in `s`.
fn sql_columns<'a>(s: &'a Sql, out: &mut Vec<&'a ColumnRef>) {
    match s {
        Sql::Value(_) => {}
        Sql::Column(c) => out.push(c),
        Sql::Not(x) | Sql::Lower(x) | Sql::Len(x) => sql_columns(x, out),
        Sql::IsNone { operand, .. }
        | Sql::InList { operand, .. }
        | Sql::InQuery { operand, .. } => sql_columns(operand, out),
        Sql::Logic { lhs, rhs, .. } | Sql::Cmp { lhs, rhs, .. } | Sql::Arith { lhs, rhs, .. } => {
            sql_columns(lhs, out);
            sql_columns(rhs, out);
        }
        Sql::Concat(a, b) => {
            sql_columns(a, out);
            sql_columns(b, out);
        }
        Sql::Text { subject, arg, .. } => {
            sql_columns(subject, out);
            sql_columns(arg, out);
        }
    }
}

const FRAG: &str = "::ouro_rt::orm::Frag";
const QUERY: &str = "::ouro_rt::orm::Query";

impl Gen<'_> {
    /// `Query::<Row>::new(handle, table, columns)` for `session.query(model)`.
    pub(crate) fn query_start(&mut self, model: DefId, session: &str) -> String {
        let table = self.orm_table(model);
        let cols: Vec<String> = self
            .orm_columns(model)
            .iter()
            .map(|(n, _)| format!("{n:?}"))
            .collect();
        let row = self.query_row_type(model);
        format!(
            "{QUERY}::<{row}>::new(({session}).0.v_handle, {table:?}, &[{}])",
            cols.join(", ")
        )
    }

    pub(crate) fn query_row_type(&self, model: DefId) -> String {
        let name = self.typed.types[model.0 as usize].name.as_str().into();
        rust_type(&Type::Named(model, name, vec![]), self.typed)
    }

    /// `query.method(args)`.
    pub(crate) fn query_call_code(
        &mut self,
        op: QueryOp,
        model: Option<DefId>,
        span: Span,
        func: &Expr,
        args: &[Arg],
    ) -> String {
        let ExprKind::Field { base, .. } = &func.kind else {
            unreachable!("a query method is called on a query")
        };
        let loc = self.loc(span);
        let recv = self.expr(base);
        if op == QueryOp::Map {
            let f = self.expr(&args[0].value);
            return format!("::ouro_rt::orm::Mapped {{ query: {recv}, f: {f} }}");
        }
        let Some(model) = model else {
            // After `select`: one value per row.
            let Type::Named(_, _, targs) = self.ty(base).clone() else {
                unreachable!("a query has a type argument")
            };
            return match op {
                QueryOp::All | QueryOp::First => {
                    let r = self.fresh();
                    let v = self.orm_from_value(&format!("{r}[0].clone()"), &targs[0]);
                    self.query_run(
                        op,
                        &recv,
                        &format!("|{r}, _| {{ let {r} = {r}.rest(); {v} }}"),
                        &loc,
                    )
                }
                _ => self.query_run(op, &recv, "", &loc),
            };
        };
        match op {
            QueryOp::Where => {
                let tree = self.query_classify(model, &args[0].value);
                let joins = self.query_joins(&[&tree]);
                let cond = self.sql_frag(&tree);
                format!("{{ let __q = {recv}; __q{joins}.where_({cond}) }}")
            }
            QueryOp::Load => {
                let paths = self.typed.loads.get(&span).cloned().unwrap_or_default();
                let mut out = format!("{{ let __q = {recv}; __q");
                for p in paths {
                    let mut c = p.clone();
                    c.path.push(c.field.clone());
                    let hops: Vec<String> = self
                        .query_hops(&c)
                        .iter()
                        .map(|h| {
                            let cols: Vec<String> =
                                h.columns.iter().map(|n| format!("{n:?}")).collect();
                            format!(
                                "::ouro_rt::orm::Hop {{ field: {:?}, order: {}, left: {}, table: {:?}, alias: {:?}, on: {:?}, columns: &[{}] }}",
                                h.field, h.order, h.left, h.table, h.alias, h.on, cols.join(", ")
                            )
                        })
                        .collect();
                    out.push_str(&format!(".load(&[{}])", hops.join(", ")));
                }
                out.push_str(" }");
                out
            }
            QueryOp::OrderBy => {
                let trees: Vec<Sql> = args
                    .iter()
                    .map(|a| self.query_classify(model, &a.value))
                    .collect();
                let joins = self.query_joins(&trees.iter().collect::<Vec<_>>());
                let parts: Vec<String> = trees.iter().map(|t| self.query_order(t)).collect();
                format!(
                    "{{ let __q = {recv}; __q{joins}.order_by(::std::vec![{}]) }}",
                    parts.join(", ")
                )
            }
            QueryOp::Select => {
                let tree = self.query_classify(model, &args[0].value);
                let joins = self.query_joins(&[&tree]);
                let col = self.sql_frag(&tree);
                let rt = rust_type(self.ty(&args[0].value), self.typed);
                format!("{{ let __q = {recv}; __q{joins}.select::<{rt}>({col}) }}")
            }
            QueryOp::Update => {
                let mut sets = Vec::new();
                for a in args {
                    let name = a.name.as_ref().expect("named field").name.clone();
                    let tree = self.query_classify(model, &a.value);
                    sets.push(format!("({name:?}, {})", self.sql_frag(&tree)));
                }
                format!("({recv}).update(::std::vec![{}], {loc})", sets.join(", "))
            }
            QueryOp::Limit | QueryOp::Offset => {
                let n = self.expr(&args[0].value);
                format!("({recv}).{}({n}, {loc})", op.name())
            }
            QueryOp::All | QueryOp::First => {
                let dec = self.orm_decoder_path(model);
                self.query_run(op, &recv, &dec, &loc)
            }
            QueryOp::Count | QueryOp::Exists | QueryOp::Delete => {
                self.query_run(op, &recv, "", &loc)
            }
            QueryOp::Map => unreachable!("handled above"),
        }
    }

    /// A running method on `recv`; `decode` is the row closure for `all` and
    /// `first`.
    fn query_run(&self, op: QueryOp, recv: &str, decode: &str, loc: &str) -> String {
        match op {
            QueryOp::All => format!("::ouro_rt::List::from_vec(({recv}).all({decode}, {loc}))"),
            QueryOp::First => format!("({recv}).first({decode}, {loc})"),
            _ => format!("({recv}).{}({loc})", op.name()),
        }
    }

    /// The `.join(...)` calls for every relationship column in `trees`.
    fn query_joins(&self, trees: &[&Sql]) -> String {
        let mut cols = Vec::new();
        for t in trees {
            sql_columns(t, &mut cols);
        }
        self.column_joins(&cols)
    }

    /// The `.join(...)` calls for every relationship `cols` pass through.
    pub(crate) fn column_joins(&self, cols: &[&ColumnRef]) -> String {
        let mut seen: Vec<String> = Vec::new();
        let mut out = String::new();
        for &c in cols {
            for h in self.query_hops(c) {
                if seen.contains(&h.alias) {
                    continue;
                }
                out.push_str(&format!(
                    ".join({}, {:?}, {:?}, {:?})",
                    h.left, h.table, h.alias, h.on
                ));
                seen.push(h.alias);
            }
        }
        out
    }

    /// The joins `c` needs, in order.
    fn query_hops(&self, c: &ColumnRef) -> Vec<Hop> {
        let mut out = Vec::new();
        let mut cur = c.model;
        let mut from = self.orm_table(cur);
        let mut left = false;
        for f in &c.path {
            let (target, optional) = self.orm_relation(cur, f);
            left |= optional;
            let alias = format!("{from}_{f}");
            let order = self
                .typed
                .record(cur)
                .and_then(|r| r.fields.iter().position(|x| x.name == format!("{f}_id")))
                .expect("a checked relationship");
            out.push(Hop {
                field: f.clone(),
                order,
                table: self.orm_table(target),
                on: format!("{alias}.id = {from}.{f}_id"),
                alias: alias.clone(),
                left,
                columns: self
                    .orm_columns(target)
                    .into_iter()
                    .map(|(n, _)| n)
                    .collect(),
            });
            from = alias;
            cur = target;
        }
        out
    }

    /// The model relationship `field` of `model` points to, and whether it
    /// is optional.
    pub(crate) fn orm_relation(&self, model: DefId, field: &str) -> (DefId, bool) {
        let ty = self
            .typed
            .record(model)
            .and_then(|r| r.fields.iter().find(|f| f.name == format!("{field}_id")))
            .map(|f| f.ty.clone())
            .expect("a checked relationship");
        match ty.without_none() {
            Type::Named(id, ..) => match self.typed.res.model_types.get(id) {
                Some(ModelRole::Id { model }) => (*model, ty.is_optional()),
                _ => unreachable!("a relationship holds an id"),
            },
            _ => unreachable!("a relationship holds an id"),
        }
    }

    /// One `order_by` argument: the column, then ` DESC` for `.desc`.
    fn query_order(&mut self, tree: &Sql) -> String {
        let desc = matches!(tree, Sql::Column(c) if c.desc);
        let frag = self.sql_frag(tree);
        if desc {
            format!("{FRAG}::desc({frag})")
        } else {
            frag
        }
    }

    fn query_classify<'e>(&self, model: DefId, e: &'e Expr) -> Sql<'e> {
        let snippet = |_| String::new();
        let cx = SqlCx {
            typed: self.typed,
            model,
            enclosing: &[],
            snippet: &snippet,
        };
        cx.classify(e, &mut Vec::new())
    }

    /// The type a value expression has where it is used.
    fn query_type_at(&self, e: &Expr) -> Type {
        self.typed
            .coercions
            .get(&e.span)
            .unwrap_or_else(|| self.ty(e))
            .clone()
    }

    /// Whether `s` is a value that may be `None`.
    fn query_optional(&self, s: &Sql) -> bool {
        matches!(s, Sql::Value(e) if matches!(self.query_type_at(e), Type::Optional(_) | Type::None))
    }

    /// A column-free expression as a `?` parameter.
    fn query_param(&mut self, e: &Expr) -> String {
        let ty = self.query_type_at(e);
        let t = self.fresh();
        let rt = rust_type(&ty, self.typed);
        let v = self.expr(e);
        let value = self.orm_to_value(&t, &ty);
        format!("{{ let {t}: {rt} = {v}; {FRAG}::value({value}) }}")
    }

    pub(crate) fn query_column(&self, c: &ColumnRef) -> String {
        let relation = self.orm_relation_field(c);
        let col = if relation {
            format!("{}_id", c.field)
        } else {
            c.field.clone()
        };
        let owner = match self.query_hops(c).last() {
            Some(h) => h.alias.clone(),
            None => self.orm_table(c.model),
        };
        format!("{FRAG}::new({:?})", format!("{owner}.{col}"))
    }

    /// Whether the last field of `c` is a relationship (stored as `_id`).
    fn orm_relation_field(&self, c: &ColumnRef) -> bool {
        let mut cur = c.model;
        for f in &c.path {
            cur = self.orm_relation(cur, f).0;
        }
        self.typed
            .models
            .get(&cur)
            .is_some_and(|m| m.relations.contains(&c.field))
    }

    /// The Rust expression, of type `Frag`, for a classified expression.
    fn sql_frag(&mut self, s: &Sql) -> String {
        match s {
            Sql::Value(e) => self.query_param(e),
            Sql::Column(c) => self.query_column(c),
            Sql::Not(x) => format!("{FRAG}::prefix(\"NOT\", {})", self.sql_frag(x)),
            Sql::Logic { and, lhs, rhs } => self.sql_logic(*and, lhs, rhs),
            Sql::Cmp { op, lhs, rhs } => {
                let is_null = matches!(op, BinOp::Eq | BinOp::NotEq)
                    && (self.query_optional(lhs) || self.query_optional(rhs));
                let sql = match (op, is_null) {
                    (BinOp::Eq, false) => "=",
                    (BinOp::Eq, true) => "IS",
                    (BinOp::NotEq, true) => "IS NOT",
                    (op, _) => op.as_str(),
                };
                self.sql_binary(sql, lhs, rhs)
            }
            Sql::IsNone { operand, negated } => {
                let x = self.sql_frag(operand);
                let op = if *negated { "IS NOT" } else { "IS" };
                format!("{FRAG}::binary({x}, {op:?}, {FRAG}::new(\"NULL\"))")
            }
            Sql::Arith { op, lhs, rhs } => self.sql_binary(op.as_str(), lhs, rhs),
            Sql::Concat(lhs, rhs) => self.sql_binary("||", lhs, rhs),
            Sql::Text { test, subject, arg } => {
                let f = match test {
                    TextTest::Contains => "contains",
                    TextTest::StartsWith => "starts_with",
                    TextTest::EndsWith => "ends_with",
                };
                let subject = self.sql_frag(subject);
                let arg = self.sql_frag(arg);
                format!("{FRAG}::{f}({subject}, {arg})")
            }
            Sql::Lower(x) => {
                let x = self.sql_frag(x);
                format!("{FRAG}::call(\"lower\", ::std::vec![{x}])")
            }
            Sql::Len(x) => {
                let x = self.sql_frag(x);
                format!("{FRAG}::call(\"length\", ::std::vec![{x}])")
            }
            Sql::InList {
                operand,
                list,
                negated,
            } => {
                let operand = self.sql_frag(operand);
                let Type::List(elem) = self.ty(list).clone() else {
                    unreachable!("`in` takes a list")
                };
                let l = self.fresh();
                let lt = rust_type(&Type::List(elem.clone()), self.typed);
                let x = self.fresh();
                let value = self.orm_to_value(&format!("{x}.clone()"), &elem);
                let list = self.expr(list);
                format!(
                    "{FRAG}::in_list({operand}, {{ let {l}: {lt} = {list}; {l}.as_slice().iter().map(|{x}| {value}).collect::<::std::vec::Vec<{VALUE}>>() }}, {negated})"
                )
            }
            Sql::InQuery {
                operand,
                query,
                negated,
            } => {
                let operand = self.sql_frag(operand);
                let q = self.expr(query);
                format!("{FRAG}::in_query({operand}, &{q}, {negated})")
            }
        }
    }

    fn sql_binary(&mut self, op: &str, lhs: &Sql, rhs: &Sql) -> String {
        let l = self.sql_frag(lhs);
        let r = self.sql_frag(rhs);
        format!("{FRAG}::binary({l}, {op:?}, {r})")
    }

    /// `and` / `or`, with a column-free side deciding at run time.
    fn sql_logic(&mut self, and: bool, lhs: &Sql, rhs: &Sql) -> String {
        // What the clause is when the column-free side decides it.
        let decided = format!("{FRAG}::new({:?})", if and { "0" } else { "1" });
        match (lhs, rhs) {
            (Sql::Value(e), other) => {
                let cond = self.expr(e);
                let other = self.sql_frag(other);
                if and {
                    format!("(if {cond} {{ {other} }} else {{ {decided} }})")
                } else {
                    format!("(if {cond} {{ {decided} }} else {{ {other} }})")
                }
            }
            (other, Sql::Value(e)) => {
                let l = self.fresh();
                let other = self.sql_frag(other);
                let cond = self.expr(e);
                if and {
                    format!("{{ let {l} = {other}; if {cond} {{ {l} }} else {{ {decided} }} }}")
                } else {
                    format!("{{ let {l} = {other}; if {cond} {{ {decided} }} else {{ {l} }} }}")
                }
            }
            _ => self.sql_binary(if and { "AND" } else { "OR" }, lhs, rhs),
        }
    }
}
