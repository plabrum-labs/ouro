//! `impl Gen` for models and sessions.
//!
//! A model is emitted like a record (and its id type like a wrapper record,
//! which is erased to `i64`). The library functions `connect`, `begin`,
//! `commit`, `rollback` and `create_tables` get compiler-written bodies that
//! call `ouro_rt::orm` (the build turns the runtime's `orm` feature on when
//! that path appears). `session.add/update/delete` become SQL statements run
//! through the runtime, with the row built from the values `RETURNING` gives
//! back. Values cross as `ouro_rt::orm::Value`: `int`, `bool` (0/1), `float`
//! and id types by `Int`/`Float`; `str`, `Date`, `DateTime` (ISO) and
//! payload-free enums (the variant name) as `Text`; `None` as `Null`.

use crate::constructs::orm::session::SessionOp;
use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::ModelRole;
use crate::pipeline::sema::types::{DefId, Type};

pub(crate) const VALUE: &str = "::ouro_rt::orm::Value";

/// The library functions whose bodies the compiler writes.
pub(crate) fn is_orm_stub(name: &str) -> bool {
    matches!(
        name,
        "connect" | "begin" | "commit" | "rollback" | "create_tables"
    )
}

impl Gen<'_> {
    /// A model and its id type, as records.
    pub(crate) fn orm_model(&mut self, decl_index: usize) {
        let res = &self.typed.res;
        let ids: Vec<DefId> = (0..res.type_decls.len())
            .filter(|&t| res.type_decls[t] == decl_index)
            .map(|t| DefId(t as u32))
            .collect();
        for id in ids {
            self.line("");
            self.record(id);
            if self.typed.models.contains_key(&id) {
                self.orm_decoder(id);
            }
        }
    }

    /// The hidden slots of `model`: one per relationship, as the slot field
    /// name (`__author`), the target model and the Rust type it holds.
    pub(crate) fn orm_slots(&self, model: DefId) -> Vec<(String, DefId, String)> {
        let Some(info) = self.typed.models.get(&model) else {
            return Vec::new();
        };
        info.relations
            .iter()
            .map(|r| {
                let (target, _) = self.orm_relation(model, r);
                let name = self.typed.types[target.0 as usize].name.as_str().into();
                let rt = rust_type(&Type::Named(target, name, vec![]), self.typed);
                (format!("__{r}"), target, rt)
            })
            .collect()
    }

    /// The path of the decoder of `model`.
    pub(crate) fn orm_decoder_path(&self, model: DefId) -> String {
        let m = self.typed.res.type_module(model);
        let name = &self.typed.types[model.0 as usize].name;
        item_path(self.typed, m, &format!("__orm_decode_{name}"))
    }

    /// `__orm_decode_Model(row, loads)`: the model's columns, then each
    /// relationship slot in declaration order.
    fn orm_decoder(&mut self, model: DefId) {
        let name = self.typed.types[model.0 as usize].name.clone();
        let row = self.query_row_type(model);
        let mut body = String::new();
        let mut parts = Vec::new();
        for (n, ty) in self.orm_columns(model) {
            let v = self.orm_from_value("__r.take()", &ty);
            let var = mangle("v", &n);
            body.push_str(&format!("let {var} = {v}; "));
            parts.push(var);
        }
        let relations = self
            .typed
            .models
            .get(&model)
            .map(|m| m.relations.clone())
            .unwrap_or_default();
        for (rel, (slot, target, _)) in relations.iter().zip(self.orm_slots(model)) {
            let dec = self.orm_decoder_path(target);
            body.push_str(&format!(
                "let {slot} = __r.relation(__l, {rel:?}, |__r, __l| {dec}(__r, __l)); "
            ));
            parts.push(slot);
        }
        let built = self.build(model, &parts, &[]);
        self.line(&format!(
            "pub(crate) fn __orm_decode_{name}(__r: &mut ::ouro_rt::orm::Row, __l: &::ouro_rt::orm::Loads) -> {row} {{ {body}{built} }}"
        ));
    }

    /// The models of the program, in declaration order.
    fn orm_models(&self) -> Vec<DefId> {
        let mut ids: Vec<DefId> = self.typed.models.keys().copied().collect();
        ids.sort_by_key(|d| d.0);
        ids
    }

    pub(crate) fn orm_table(&self, model: DefId) -> String {
        self.typed
            .models
            .get(&model)
            .and_then(|m| m.table.clone())
            .expect("a checked model has a table")
    }

    /// The columns of `model`: `id` first as declared, then the rest in
    /// declaration order, with the lowered names and types.
    pub(crate) fn orm_columns(&self, model: DefId) -> Vec<(String, Type)> {
        let info = self.typed.record(model).expect("a model is a record");
        info.fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone()))
            .collect()
    }

    /// `CREATE TABLE IF NOT EXISTS ...` for `model`.
    fn orm_ddl(&self, model: DefId) -> String {
        let mut cols = Vec::new();
        for (name, ty) in self.orm_columns(model) {
            if name == "id" {
                cols.push("id INTEGER PRIMARY KEY".to_string());
                continue;
            }
            let (inner, optional) = match &ty {
                Type::Optional(t) => (&**t, true),
                t => (t, false),
            };
            let sql = match self.orm_base(inner) {
                Type::Int | Type::Bool => "INTEGER",
                Type::Float => "REAL",
                _ => "TEXT",
            };
            let mut col = format!("{name} {sql}");
            if !optional {
                col.push_str(" NOT NULL");
            }
            if let Type::Named(id, ..) = inner {
                if let Some(ModelRole::Id { model: target }) = self.typed.res.model_types.get(id) {
                    col.push_str(&format!(" REFERENCES {}(id)", self.orm_table(*target)));
                }
            }
            cols.push(col);
        }
        format!(
            "CREATE TABLE IF NOT EXISTS {} ({})",
            self.orm_table(model),
            cols.join(", ")
        )
    }

    /// `t` with an erased wrapper (an id type) replaced by what it wraps.
    fn orm_base<'t>(&'t self, t: &'t Type) -> &'t Type {
        match t {
            Type::Named(id, ..) => match self.typed.wrapped_base(*id) {
                Some(base) => self.orm_base(base),
                None => t,
            },
            _ => t,
        }
    }

    /// The Rust expression `e` of type `t` as a `Value`.
    pub(crate) fn orm_to_value(&mut self, e: &str, t: &Type) -> String {
        match self.orm_base(t).clone() {
            Type::Int => format!("{VALUE}::Int({e})"),
            Type::Bool => format!("{VALUE}::Int(::std::primitive::i64::from({e}))"),
            Type::Float => format!("{VALUE}::Float({e})"),
            Type::None => format!("{{ let _: () = {e}; {VALUE}::Null }}"),
            Type::Str => format!("{VALUE}::Text(::std::string::ToString::to_string(&{e}))"),
            Type::Date => format!("{VALUE}::Text(::ouro_rt::orm::date_text(&{e}))"),
            Type::DateTime => format!("{VALUE}::Text({e}.iso())"),
            Type::Optional(inner) => {
                let x = self.fresh();
                let some = self.orm_to_value(&x, &inner);
                format!(
                    "match {e} {{ ::std::option::Option::Some({x}) => {some}, ::std::option::Option::None => {VALUE}::Null }}"
                )
            }
            Type::Named(id, ..) => {
                let info = self.typed.enum_info(id).expect("a stored enum");
                let m = self.typed.res.type_module(id);
                let d = item_path(
                    self.typed,
                    m,
                    &mangle("d", &self.typed.types[id.0 as usize].name),
                );
                let arms: Vec<String> = info
                    .variants
                    .iter()
                    .map(|v| {
                        format!(
                            "{d}::{} => {VALUE}::Text(::std::string::String::from({:?}))",
                            mangle("c", &v.name),
                            v.name
                        )
                    })
                    .collect();
                format!("match &*({e}).0 {{ {} }}", arms.join(", "))
            }
            other => unreachable!("`{other}` can't be stored"),
        }
    }

    /// The Rust expression `e` (a `Value`) as a value of type `t`.
    pub(crate) fn orm_from_value(&mut self, e: &str, t: &Type) -> String {
        match self.orm_base(t).clone() {
            Type::Int => format!("::ouro_rt::orm::int({e})"),
            Type::Bool => format!("::ouro_rt::orm::boolean({e})"),
            Type::Float => format!("::ouro_rt::orm::float({e})"),
            Type::Str => format!("::ouro_rt::Str::from(::ouro_rt::orm::text({e}))"),
            Type::Date => format!("::ouro_rt::orm::date({e})"),
            Type::DateTime => format!("::ouro_rt::orm::datetime({e})"),
            Type::Optional(inner) => {
                let x = self.fresh();
                let some = self.orm_from_value(&x, &inner);
                format!(
                    "{{ let {x} = {e}; if ::ouro_rt::orm::is_null(&{x}) {{ ::std::option::Option::None }} else {{ let {x} = {x}; ::std::option::Option::Some({some}) }} }}"
                )
            }
            Type::Named(id, ..) => {
                let info = self.typed.enum_info(id).expect("a stored enum");
                let arms: Vec<String> = (0..info.variants.len())
                    .map(|i| {
                        format!(
                            "{:?} => {}",
                            info.variants[i].name,
                            self.build_variant(id, i, &[], &[])
                        )
                    })
                    .collect();
                format!(
                    "match ::ouro_rt::orm::text({e}).as_str() {{ {}, _ => ::std::unreachable!() }}",
                    arms.join(", ")
                )
            }
            other => unreachable!("`{other}` can't be stored"),
        }
    }

    /// The row of `model` built from `row`, a `Vec<Value>` in column order.
    pub(crate) fn orm_row(&mut self, model: DefId, row: &str) -> String {
        let mut parts = Vec::new();
        for (i, (name, ty)) in self.orm_columns(model).into_iter().enumerate() {
            let v = self.orm_from_value(&format!("{row}[{i}].clone()"), &ty);
            parts.push(format!("{}: {v}", mangle("v", &name)));
        }
        self.build(model, &parts, &[])
    }

    /// `session.add(Model, ...)`, `session.update(row, ...)` and
    /// `session.delete(row)`.
    pub(crate) fn session_call_code(
        &mut self,
        op: SessionOp,
        model: DefId,
        span: crate::driver::span::Span,
        func: &Expr,
        args: &[Arg],
    ) -> String {
        let ExprKind::Field { base, .. } = &func.kind else {
            unreachable!("a session method is called on a session")
        };
        if op == SessionOp::Query {
            let recv = self.expr(base);
            return self.query_start(model, &recv);
        }
        let loc = self.loc(span);
        let table = self.orm_table(model);
        let s = self.fresh();
        let recv = self.expr(base);
        let mut out = format!("{{ let {s} = ({recv}).0.v_handle; ");
        let cols = self.orm_columns(model);
        let returning = cols
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if op == SessionOp::Delete {
            let row = self.expr(&args[0].value);
            out.push_str(&format!(
                "::ouro_rt::orm::exec_one({s}, \"DELETE FROM {table} WHERE id = ?1\", &[{VALUE}::Int(({row}).0.v_id)], {loc}); }}"
            ));
            return out;
        }
        // The row (for update) comes first, then the fields as written.
        let rest = if op == SessionOp::Update {
            let row = self.fresh();
            let e = self.expr(&args[0].value);
            out.push_str(&format!("let {row} = {e}; "));
            out.push_str(&format!("let __id = {row}.0.v_id; "));
            &args[1..]
        } else {
            &args[1..]
        };
        let mut given: Vec<(String, String)> = Vec::new();
        for a in rest {
            let name = a.name.as_ref().expect("named field").name.clone();
            let ty = cols
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, t)| t.clone())
                .expect("a checked field");
            let t = self.fresh();
            let v = self.expr(&a.value);
            let value = self.orm_to_value(&t, &ty);
            let rt = rust_type(&ty, self.typed);
            out.push_str(&format!("let {t}: {rt} = {v}; "));
            given.push((name, value));
        }
        let (sql, values): (String, Vec<String>);
        if op == SessionOp::Add {
            // Defaults are evaluated here, once per insert.
            let defaults = self.typed.record(model).expect("a model").fields.clone();
            for f in defaults {
                if f.name == "id" || given.iter().any(|(n, _)| *n == f.name) {
                    continue;
                }
                let default = f.default.as_ref().expect("a missing field has a default");
                let t = self.fresh();
                let v = self.expr(default);
                let value = self.orm_to_value(&t, &f.ty);
                let rt = rust_type(&f.ty, self.typed);
                out.push_str(&format!("let {t}: {rt} = {v}; "));
                given.push((f.name.clone(), value));
            }
            let names: Vec<&str> = given.iter().map(|(n, _)| n.as_str()).collect();
            sql = if names.is_empty() {
                format!("INSERT INTO {table} DEFAULT VALUES RETURNING {returning}")
            } else {
                let marks: Vec<String> = (1..=names.len()).map(|i| format!("?{i}")).collect();
                format!(
                    "INSERT INTO {table} ({}) VALUES ({}) RETURNING {returning}",
                    names.join(", "),
                    marks.join(", ")
                )
            };
            values = given.iter().map(|(_, v)| v.clone()).collect();
        } else {
            let sets: Vec<String> = given
                .iter()
                .enumerate()
                .map(|(i, (n, _))| format!("{n} = ?{}", i + 1))
                .collect();
            sql = format!(
                "UPDATE {table} SET {} WHERE id = ?{} RETURNING {returning}",
                sets.join(", "),
                given.len() + 1
            );
            let mut v: Vec<String> = given.iter().map(|(_, v)| v.clone()).collect();
            v.push(format!("{VALUE}::Int(__id)"));
            values = v;
        }
        let r = self.fresh();
        let func = if op == SessionOp::Add {
            "insert_returning"
        } else {
            "update_returning"
        };
        out.push_str(&format!(
            "let {r} = ::ouro_rt::orm::{func}({s}, {sql:?}, &[{}], {loc}); ",
            values.join(", ")
        ));
        let row = self.orm_row(model, &r);
        out.push_str(&row);
        out.push_str(" }");
        out
    }

    /// The compiler-written body of one of the library's functions.
    pub(crate) fn orm_stub(&mut self, decl: &Decl) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked function has a signature");
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|p| format!("{}: {}", mangle("v", &p.name), rust_type(&p.ty, self.typed)))
            .collect();
        let ret = rust_type(&sig.ret, self.typed);
        let name = decl.name.name.as_str();
        let loc = self.loc(decl.name.span);
        let handle = |i: usize| format!("{}.0.v_handle", mangle("v", &sig.params[i].name));
        let wrap = |g: &Self, h: &str| match &sig.ret {
            Type::Named(id, ..) => g.build(*id, &[format!("v_handle: {h}")], &[]),
            _ => unreachable!("returns a record"),
        };
        let body = match name {
            "connect" => {
                let h = format!(
                    "::ouro_rt::orm::connect(&{}, {loc})",
                    mangle("v", &sig.params[0].name)
                );
                wrap(self, &h)
            }
            "begin" => {
                let h = format!("::ouro_rt::orm::begin({}, {loc})", handle(0));
                wrap(self, &h)
            }
            "commit" => format!("::ouro_rt::orm::commit({}, {loc})", handle(0)),
            "rollback" => format!("::ouro_rt::orm::rollback({}, {loc})", handle(0)),
            "create_tables" => {
                let mut stmts = String::new();
                for m in self.orm_models() {
                    let ddl = self.orm_ddl(m);
                    stmts.push_str(&format!(
                        "::ouro_rt::orm::exec_db({}, {ddl:?}, &[], {loc}); ",
                        handle(0)
                    ));
                }
                stmts
            }
            _ => unreachable!("not an orm stub"),
        };
        self.line(&format!(
            "pub(crate) fn {}({}) -> {ret} {{ {body} }}",
            mangle("f", name),
            params.join(", ")
        ));
    }
}
