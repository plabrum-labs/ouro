use std::collections::HashMap;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::{article, is_lambda, Ctx};
use crate::pipeline::sema::checker::{strip_parens, Checker};
use crate::pipeline::sema::infer::{Infer, Pending, PendingCtx};
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::did_you_mean;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::typed::{Access, CallKind, DatePart, MemberRef};
use crate::pipeline::sema::types::{DefId, Type};

impl Checker<'_> {
    /// Fields (with their defaults checked), methods and properties of a
    /// record, and whether it declares `implements Eq`.
    /// Check the field defaults of every record against the field types.
    /// A default runs wherever the record is built, so it can't see the
    /// other fields or raise.
    pub(crate) fn field_defaults(&mut self) {
        let module = self.module;
        for i in 0..self.typed.types.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            if decl.head != DeclHead::Record {
                continue;
            }
            let tmark = self.tparams.len();
            let params = self.typed.types[i].params.clone();
            self.push_tparams(&params);
            for member in &decl.members {
                let Member::Field(f) = member else { continue };
                let Some(default) = &f.default else { continue };
                let Some(ty) = self
                    .typed
                    .any_record(id)
                    .and_then(|r| r.fields.iter().find(|x| x.name == f.name.name))
                    .map(|x| x.ty.clone())
                else {
                    continue;
                };
                self.check_detached(default, &ty, f.ty.span, "a field default");
            }
            self.tparams.truncate(tmark);
        }
    }

    pub(crate) fn record_info(
        &mut self,
        decl: &Decl,
        index: usize,
        members: &HashMap<(usize, usize), FuncId>,
    ) -> RecordInfo {
        let mut info = RecordInfo::default();
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for (m, member) in decl.members.iter().enumerate() {
            let name = match member {
                Member::Field(f) => &f.name,
                Member::Decl(d) => &d.name,
                Member::Const(c) => &c.name,
            };
            if let Some(&first) = seen.get(name.name.as_str()) {
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!(
                            "`{}` is already declared in `{}`",
                            name.name, decl.name.name
                        ),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(&name.name, name.span);
            if decl.value.is_some() && name.name == "value" {
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!(
                            "`value` is the value `{}` wraps, so it can't be declared again",
                            decl.name.name
                        ),
                    )
                    .with_note("choose another name"),
                );
                continue;
            }
            match member {
                Member::Field(f) => {
                    let ty = self.lower(&f.ty, false);
                    info.fields.push(FieldInfo {
                        name: f.name.name.clone(),
                        span: f.name.span,
                        ty,
                        default: f.default.clone(),
                        private: f.private.is_some(),
                    });
                }
                Member::Const(_) => {}
                Member::Decl(d) => {
                    if let Some(&f) = members.get(&(index, m)) {
                        info.funcs.push((d.name.name.clone(), f));
                    }
                }
            }
        }
        (info.eq, info.invalid, info.json) = self.relation(decl, "record");
        info
    }

    /// The record a field of type `t` holds directly (not through an
    /// optional or a list), looking through records that wrap a value.
    pub(crate) fn direct_record(&self, t: &Type) -> Option<DefId> {
        match t {
            Type::Named(id, ..) if self.typed.record(*id).is_some() => Some(*id),
            Type::Named(id, ..) => self.direct_record(self.typed.wrapped_base(*id)?),
            _ => None,
        }
    }

    /// Whether record `at` leads back to `target` through fields that hold
    /// records directly. `path` collects the records on the way.
    pub(crate) fn leads_to(
        &self,
        at: DefId,
        target: DefId,
        seen: &mut Vec<DefId>,
        path: &mut Vec<DefId>,
    ) -> bool {
        let Some(info) = self.typed.record(at) else {
            return false;
        };
        for f in &info.fields {
            let Some(next) = self.direct_record(&f.ty) else {
                continue;
            };
            if next == target {
                return true;
            }
            if !seen.contains(&next) {
                seen.push(next);
                path.push(next);
                if self.leads_to(next, target, seen, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }

    /// A record that contains itself directly would be infinitely large.
    /// Reported once per cycle, at the first record of the cycle.
    pub(crate) fn check_size(&mut self, id: DefId) {
        let Some(info) = self.typed.record(id) else {
            return;
        };
        let name = self.typed.types[id.0 as usize].name.clone();
        for f in info.fields.clone() {
            let Some(next) = self.direct_record(&f.ty) else {
                continue;
            };
            let mut path = vec![next];
            if next != id && !self.leads_to(next, id, &mut vec![next], &mut path) {
                continue;
            }
            if path.iter().any(|r| r.0 < id.0) {
                return;
            }
            let label = if next == id {
                format!("`{}` holds a `{name}` directly", f.name)
            } else {
                let next_name = &self.typed.types[next.0 as usize].name;
                format!(
                    "`{}` holds a `{next_name}`, which leads back to `{name}`",
                    f.name
                )
            };
            self.err(
                Diagnostic::error(f.span, format!("the record `{name}` would be infinitely large"))
                    .with_primary_label(label)
                    .with_note(format!(
                        "a record can only contain itself through an optional field, as in `{}: {} | None`",
                        f.name, f.ty
                    )),
            );
            return;
        }
    }

    /// `Record.field`: a `Field[Record, T]`, the field as a value with its
    /// `name` and a `get` that reads it from a row. `None` unless `base` names
    /// a record with that field.
    pub(crate) fn field_ref(&mut self, e: &Expr, base: &Expr, name: &Ident) -> Option<Type> {
        let sb = strip_parens(base);
        if !matches!(sb.kind, ExprKind::Name(_)) {
            return None;
        }
        let Some(Res::Type(id)) = self.typed.res.uses.get(&sb.span).copied() else {
            return None;
        };
        let info = self.typed.record(id)?;
        let i = info.fields.iter().position(|f| f.name == name.name)?;
        let (fty, private) = (info.fields[i].ty.clone(), info.fields[i].private);
        let tname = self.typed.types[id.0 as usize].name.clone();
        self.typed.expr_types.insert(base.span, Type::Error);
        let Some(field) = self.typed.res.prelude_item("Field") else {
            return Some(Type::Error);
        };
        if private && !self.in_file_of(id, name.span) {
            self.private_member(id, name, "field");
        }
        self.typed
            .member_refs
            .insert(name.span, MemberRef::Field(id, i));
        self.typed.accesses.insert(e.span, Access::FieldRef(id, i));
        let tparams = self.typed.types[id.0 as usize].params.clone();
        if tparams.is_empty() {
            let row = self.named_type(id);
            return Some(Type::Named(field, "Field".into(), vec![row, fty]));
        }
        let args: Vec<Type> = tparams
            .iter()
            .map(|p| Type::Param(p.id, p.name.as_str().into()))
            .collect();
        let row = Type::Named(id, tname.as_str().into(), args);
        let generic = Type::Named(field, "Field".into(), vec![row, fty]);
        let mut inf = Infer::new(tparams.clone());
        if let Some(h) = self.cur_hint.clone() {
            let _ = inf.unify(&generic, h.without_none(), e.span);
        }
        let at = Expr {
            kind: ExprKind::Error,
            span: e.span,
        };
        let Some(targs) = self.finish_infer(inf, &at, &format!("{tname}.{}", name.name)) else {
            return Some(Type::Error);
        };
        let map: Vec<_> = tparams
            .iter()
            .zip(&targs)
            .map(|(p, t)| (p.id, t.clone()))
            .collect();
        self.typed.instances.insert(e.span, targs);
        Some(generic.subst(&map))
    }

    /// `base.name`: a field, a property, or a wrapped value's `.value`.
    pub(crate) fn field(&mut self, e: &Expr, base: &Expr, name: &Ident) -> Type {
        if let Some(id) = self.enum_type_name(base) {
            self.typed.expr_types.insert(base.span, Type::Error);
            return self.variant_value(e, id, name);
        }
        // `X.descriptor` of a `posting X`.
        if let Some(imp) = self.impl_name(base) {
            if name.name == "descriptor" && self.typed.imp(imp).is_some_and(|i| i.posting) {
                self.typed.expr_types.insert(base.span, Type::Error);
                self.typed.accesses.insert(e.span, Access::Descriptor(imp));
                return match self.descriptor_type(imp) {
                    Some((_, t)) => t,
                    None => Type::Error,
                };
            }
        }
        if let Some(t) = self.method_value(e, base, name) {
            return t;
        }
        if let Some(t) = self.field_ref(e, base, name) {
            return t;
        }
        let bt = self.synth(base);
        let n = &name.name;
        match &bt {
            Type::Error => Type::Error,
            Type::Named(id, tname, targs) => {
                let id = *id;
                let map = self.typed.types[id.0 as usize].instance(targs);
                if let (Some(base), "value") = (self.typed.wrapped_base(id), n.as_str()) {
                    let base = base.clone();
                    self.typed.accesses.insert(e.span, Access::Value);
                    return self.narrowed(e).unwrap_or(base);
                }
                if self.is_orm_hidden(id) {
                    self.err(
                        Diagnostic::error(name.span, format!("`{n}` of `{tname}` can't be read"))
                            .with_note(
                                "a query is used through its methods, as in `q.where(...).all()`",
                            ),
                    );
                    return Type::Error;
                }
                if let Some(info) = self.typed.any_record(id) {
                    if let Some(i) = info.fields.iter().position(|f| f.name == *n) {
                        let ty = info.fields[i].ty.subst(&map);
                        if info.fields[i].private && !self.in_file_of(id, name.span) {
                            self.private_member(id, name, "field");
                        }
                        self.typed.accesses.insert(e.span, Access::Field(id, i));
                        self.typed
                            .member_refs
                            .insert(name.span, MemberRef::Field(id, i));
                        return self.narrowed(e).unwrap_or(ty);
                    }
                    if let Some(f) = self.typed.member_func(id, n) {
                        self.typed.member_refs.insert(name.span, MemberRef::Func(f));
                        let decl = self.typed.res.func_decl(self.module, f);
                        if decl.private.is_some() && !self.in_file_of(id, name.span) {
                            self.private_member(id, name, "property");
                        }
                        if decl.head == DeclHead::Property {
                            self.typed.accesses.insert(e.span, Access::Property(f));
                            return match &self.typed.sigs[f.0 as usize] {
                                Some(sig) => sig.ret.clone(),
                                None => Type::Error,
                            };
                        }
                        let b = self.short(base, "x");
                        self.err(
                            Diagnostic::error(
                                name.span,
                                format!("`{n}` is a method; call it with `{b}.{n}(...)`"),
                            )
                            .with_note(format!(
                                "to pass it as a function, write `{tname}.{n}`, which takes the `{tname}` first"
                            )),
                        );
                        return Type::Error;
                    }
                    if let Some(ty) = self.relation_read(e, name, id) {
                        return ty;
                    }
                    self.no_member(name, id, "field");
                    return Type::Error;
                }
                if self.typed.contract(id).is_some() {
                    return self.contract_field(e, base, name, id, targs);
                }
                Type::Error
            }
            Type::Date => {
                let part = match n.as_str() {
                    "year" => DatePart::Year,
                    "month" => DatePart::Month,
                    "day" => DatePart::Day,
                    "weekday" => DatePart::Weekday,
                    _ => {
                        self.err(
                            Diagnostic::error(name.span, format!("`Date` has no field `{n}`"))
                                .with_note("a `Date` has `.year`, `.month`, `.day` and `.weekday`"),
                        );
                        return Type::Error;
                    }
                };
                self.typed.accesses.insert(e.span, Access::Date(part));
                Type::Int
            }
            Type::Optional(inner)
                if matches!(**inner, Type::Named(..) | Type::Date | Type::DateTime) =>
            {
                self.might_be_none(base, &bt);
                Type::Error
            }
            Type::Union(_) => {
                self.err(
                    Diagnostic::error(name.span, format!("{} has no field `{n}`", article(&bt)))
                        .with_note(
                            "match it first: `match x:` with a `case Member as m:` for each member",
                        ),
                );
                Type::Error
            }
            _ => {
                self.err(Diagnostic::error(
                    name.span,
                    format!("{} has no field `{n}`", article(&bt)),
                ));
                Type::Error
            }
        }
    }

    /// The named arguments of a constructor (`construct`) or a `replace`
    /// (after its first argument), matched to the record's fields.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_args<'e>(
        &mut self,
        call: &Expr,
        id: DefId,
        rname: &str,
        record: &RecordInfo,
        args: &'e [Arg],
        construct: bool,
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        let rspan = self.typed.types[id.0 as usize].span;
        if construct && self.is_model_type(id) {
            self.err(
                Diagnostic::error(
                    call.span,
                    format!("`{rname}` is a model and can't be constructed"),
                )
                .with_label(rspan, format!("`{rname}` is declared here"))
                .with_note("rows come from a session: `session.add(...)` makes one"),
            );
            return;
        }
        if construct && self.is_orm_hidden(id) {
            self.err(
                Diagnostic::error(call.span, format!("`{rname}` can't be constructed"))
                    .with_label(rspan, format!("`{rname}` is declared here"))
                    .with_note("a query comes from a session: `session.query(Model)`"),
            );
            return;
        }
        let outside = !self.in_file_of(id, call.span);
        if construct && outside {
            let private: Vec<String> = record
                .fields
                .iter()
                .filter(|f| f.private)
                .map(|f| format!("`{}`", f.name))
                .collect();
            if !private.is_empty() {
                let what = if private.len() == 1 {
                    "field"
                } else {
                    "fields"
                };
                self.err(
                    Diagnostic::error(
                        call.span,
                        format!("`{rname}` can't be constructed here: it has private {what} {}", private.join(", ")),
                    )
                    .with_label(rspan, format!("`{rname}` is declared here"))
                    .with_note("a record with `private` fields can only be constructed in the file that declares it"),
                );
            }
        }
        let mut filled: Vec<Option<Span>> = vec![None; record.fields.len()];
        let mut suppress_missing = false;
        let positional: Vec<&Arg> = args.iter().filter(|a| a.name.is_none()).collect();
        if let Some(first) = positional.first() {
            suppress_missing = true;
            let example = record
                .fields
                .iter()
                .map(|f| format!("{}=...", f.name))
                .collect::<Vec<_>>()
                .join(", ");
            let message = if construct {
                format!("`{rname}` must be constructed with named fields")
            } else {
                "`replace` takes the fields to change as named arguments".to_string()
            };
            let note = if construct {
                format!("write `{rname}({example})`")
            } else {
                format!(
                    "write `replace(x, {}=...)`",
                    record.fields.first().map_or("field", |f| f.name.as_str())
                )
            };
            self.err(
                Diagnostic::error(first.span, message)
                    .with_primary_label("this argument has no field name")
                    .with_note(note),
            );
        }
        for a in &positional {
            self.synth(&a.value);
        }
        for a in args {
            let Some(kw) = &a.name else { continue };
            match record.fields.iter().position(|f| f.name == kw.name) {
                None => {
                    suppress_missing = true;
                    let mut d = Diagnostic::error(
                        kw.span,
                        format!("`{rname}` has no field named `{}`", kw.name),
                    )
                    .with_label(rspan, format!("`{rname}` is declared here"));
                    if let Some(s) =
                        did_you_mean(&kw.name, record.fields.iter().map(|f| f.name.as_str()))
                    {
                        d = d.with_note(format!("did you mean `{s}`?"));
                    } else if record.funcs.iter().any(|(n, _)| *n == kw.name) {
                        d = d.with_note(format!(
                            "`{}` is computed, not stored, so it can't be given",
                            kw.name
                        ));
                    }
                    self.err(d);
                    self.synth(&a.value);
                }
                Some(i) => {
                    self.typed
                        .member_refs
                        .insert(kw.span, MemberRef::Field(id, i));
                    if !construct && outside && record.fields[i].private {
                        self.private_member(id, kw, "field");
                    }
                    if let Some(first) = filled[i] {
                        suppress_missing = true;
                        self.err(
                            Diagnostic::error(
                                kw.span,
                                format!("field `{}` is given twice", kw.name),
                            )
                            .with_label(first, "first given here"),
                        );
                        self.synth(&a.value);
                    } else {
                        let field = &record.fields[i];
                        match infer {
                            Some(inf) if field.ty.has_params() => {
                                let hint = inf.hint(&field.ty);
                                let lambda = is_lambda(&a.value);
                                let found = (!lambda && !self.needs_expected(&a.value))
                                    .then(|| self.synth_with(&a.value, hint));
                                if let Some(found) = &found {
                                    if !self.unify_arg(inf, &field.ty, found, &a.value) {
                                        filled[i] = Some(a.span);
                                        continue;
                                    }
                                }
                                inf.pending.push(Pending {
                                    expr: &a.value,
                                    found,
                                    pat: field.ty.clone(),
                                    ctx: PendingCtx::Field {
                                        record: rname.to_string(),
                                        field: field.clone(),
                                    },
                                    lambda,
                                });
                            }
                            _ => self.check(
                                &a.value,
                                &field.ty,
                                &Ctx::Field {
                                    record: rname,
                                    field,
                                },
                            ),
                        }
                        filled[i] = Some(a.span);
                    }
                }
            }
        }
        if !construct || suppress_missing {
            return;
        }
        let missing: Vec<&FieldInfo> = record
            .fields
            .iter()
            .zip(&filled)
            .filter(|(f, given)| given.is_none() && f.default.is_none())
            .map(|(f, _)| f)
            .collect();
        if missing.is_empty() {
            return;
        }
        let names: Vec<String> = missing.iter().map(|f| format!("`{}`", f.name)).collect();
        let list = match names.as_slice() {
            [one] => format!("field {one}"),
            [init @ .., last] => format!("fields {} and {last}", init.join(", ")),
            [] => unreachable!(),
        };
        let mut d = Diagnostic::error(call.span, format!("missing {list} in `{rname}(...)`"));
        for f in &missing {
            d = d.with_label(f.span, format!("`{}` has no default", f.name));
        }
        if let Some(opt) = missing.iter().find(|f| f.ty.is_optional()) {
            d = d.with_note(format!(
                "a field of type `{}` still needs a value unless it declares a default; pass `{}=None`, or declare `{}: {} = None`",
                opt.ty, opt.name, opt.name, opt.ty
            ));
        } else {
            d = d.with_note("every field without a default must be given");
        }
        self.err(d);
    }

    /// `replace(record, field=value, ...)`: checked like a constructor.
    pub(crate) fn replace_call(&mut self, call: &Expr, args: &[Arg]) -> Type {
        let usage =
            "`replace` takes a record and the fields to change, as in `replace(inv, total=0)`";
        let Some(first) = args.first().filter(|a| a.name.is_none()) else {
            self.synth_args(args);
            self.err(Diagnostic::error(call.span, usage));
            return Type::Error;
        };
        let bt = self.synth(&first.value);
        let rest = &args[1..];
        match &bt {
            Type::Error => {
                self.synth_args(rest);
                Type::Error
            }
            Type::Named(id, name, targs) if self.typed.record(*id).is_some() => {
                let id = *id;
                let mut record = self.typed.record(id).cloned().unwrap();
                // A generic record's fields, at this value's type arguments.
                let map = self.typed.types[id.0 as usize].instance(targs);
                for f in &mut record.fields {
                    f.ty = f.ty.subst(&map);
                }
                let name = name.to_string();
                self.typed.calls.insert(call.span, CallKind::Replace(id));
                self.checked_build(call, id);
                self.record_args(call, id, &name, &record, rest, false, &mut None);
                bt.clone()
            }
            Type::Optional(inner) if matches!(**inner, Type::Named(..)) => {
                self.might_be_none(&first.value, &bt);
                self.synth_args(rest);
                Type::Error
            }
            _ => {
                self.err(
                    Diagnostic::error(
                        first.value.span,
                        format!("`replace` works only on records, not on {}", article(&bt)),
                    )
                    .with_primary_label(format!("this is `{bt}`")),
                );
                self.synth_args(rest);
                Type::Error
            }
        }
    }
}
