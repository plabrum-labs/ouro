use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::exhaust::{self, Ctor, TPat, TPatKind, P};
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::*;
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::{bool_value, int_value, v};

impl Checker<'_> {
    pub(crate) fn match_stmt(&mut self, stmt: v::Stmt, scrutinee: v::Expr, arms: &[v::Case]) {
        let ty = self.synth(scrutinee);
        let path = self.path_of(scrutinee);
        let types = self.typed.types.clone();
        let env = exhaust::Env { types: &types };
        // The constructor skeletons of the arms without a guard so far.
        let mut rows: Vec<Vec<P>> = Vec::new();
        // Parser recovery may have dropped or joined cases.
        let mut checkable = !ty.is_error() && !self.damaged;
        let mut any_guard = false;
        for arm in arms {
            let errors_before = self.diags.len();
            let none_covered = matches!(ty, Type::Optional(_))
                && checkable
                && !exhaust::useful(
                    &env,
                    &rows,
                    &[P::Ctor(Ctor::None, Vec::new())],
                    std::slice::from_ref(&ty),
                );
            let rest = if checkable {
                union_rest(&env, &rows, &ty)
            } else {
                None
            };
            let tp = match rest.and_then(|r| self.rest_capture(arm.pattern(), &ty, r)) {
                Some(tp) => tp,
                None => self.pattern(arm.pattern(), &ty, none_covered),
            };
            if self.diags.len() > errors_before || matches!(arm.pattern(), v::Pattern::PError(_)) {
                checkable = false;
            }
            let skeleton = tp.skeleton();
            let mark = self.narrow.len();
            if let (Some(path), Type::Optional(inner)) = (&path, &ty) {
                if tp.always_some() || none_covered {
                    self.narrow.push((path.clone(), (**inner).clone()));
                }
            }
            if let Some(g) = arm.guard() {
                any_guard = true;
                self.condition(g);
                let (when_true, _) = self.facts(g);
                self.narrow.extend(when_true);
            }
            self.block(arm.body());
            self.narrow.truncate(mark);
            if checkable
                && !exhaust::useful(
                    &env,
                    &rows,
                    std::slice::from_ref(&skeleton),
                    std::slice::from_ref(&ty),
                )
            {
                let header = arm.pattern().span().start.min(arm.span().start);
                let span = Span::new(arm.span().file, header, arm.pattern().span().end);
                self.err(
                    Diagnostic::error(span, "this case can never match")
                        .with_primary_label(
                            "every value it would match is handled by the cases above",
                        )
                        .with_note(
                            "remove it, or move it above the case that handles those values",
                        ),
                );
            }
            if arm.guard().is_none() {
                rows.push(vec![skeleton]);
            }
            self.typed.arms.insert(arm.span(), tp);
        }
        if !checkable || arms.is_empty() {
            return;
        }
        if let Some(example) = exhaust::missing(&env, &rows, std::slice::from_ref(&ty)) {
            let shown = exhaust::show(&env, &example[0], &ty);
            let head = scrutinee.span().start.min(stmt.span().start);
            let span = Span::new(
                stmt.span().file,
                stmt.span().start,
                scrutinee.span().end.max(head),
            );
            let mut d = Diagnostic::error(span, "this `match` doesn't handle every case")
                .with_primary_label(if shown == "_" {
                    "some values aren't handled".to_string()
                } else {
                    format!("`{shown}` isn't handled")
                });
            if shown == "_" {
                d = d.with_note("add a `case _:` to handle everything else");
            } else {
                d = d.with_note(format!(
                    "add a `case {shown}:`, or a `case _:` to handle everything else"
                ));
            }
            if any_guard {
                d = d.with_note("a `case` with an `if` guard might not match, so it doesn't count as handling its pattern");
            }
            self.err(d);
        }
    }

    /// A bare capture (`case x:` or `case _ as x:`) after earlier cases
    /// handled some members of a union: it binds what is left, as `rest`.
    fn rest_capture(&mut self, p: v::Pattern, ty: &Type, rest: Type) -> Option<TPat> {
        let name = match p {
            v::Pattern::PParen(inner) => return self.rest_capture(inner.inner(), ty, rest),
            v::Pattern::PBind(b) => b.name(),
            v::Pattern::PAs(a) if matches!(a.pattern(), v::Pattern::PWild(_)) => a.name(),
            _ => return None,
        };
        let id = *self.typed.res.bindings.get(&name.span())?;
        self.typed.local_types[id.0 as usize] = rest;
        Some(TPat {
            kind: TPatKind::Rest(id),
            ty: ty.clone(),
        })
    }

    /// Check `p` against a value of type `ty`. `none_covered`: `ty` is
    /// `T | None` and an earlier case already handled `None`, so a binding
    /// here has type `T`.
    pub(crate) fn pattern(&mut self, p: v::Pattern, ty: &Type, none_covered: bool) -> TPat {
        let wrap_some = |inner: TPat, ty: &Type| TPat {
            kind: TPatKind::Ctor(Ctor::Some, vec![inner]),
            ty: ty.clone(),
        };
        match p {
            v::Pattern::PError(_) => TPat::wild(ty.clone()),
            v::Pattern::PWild(_) => TPat::wild(ty.clone()),
            v::Pattern::PParen(inner) => self.pattern(inner.inner(), ty, none_covered),
            v::Pattern::PBind(b) => {
                let Some(&id) = self.typed.res.bindings.get(&b.name().span()) else {
                    return TPat::wild(ty.clone());
                };
                match ty {
                    Type::Optional(inner) if none_covered => {
                        self.typed.local_types[id.0 as usize] = (**inner).clone();
                        let bind = TPat {
                            kind: TPatKind::Bind(id),
                            ty: (**inner).clone(),
                        };
                        wrap_some(bind, ty)
                    }
                    _ => {
                        self.typed.local_types[id.0 as usize] = ty.clone();
                        TPat {
                            kind: TPatKind::Bind(id),
                            ty: ty.clone(),
                        }
                    }
                }
            }
            v::Pattern::PAs(a) => {
                let inner = self.pattern(a.pattern(), ty, none_covered);
                let Some(&id) = self.typed.res.bindings.get(&a.name().span()) else {
                    return inner;
                };
                self.bind_as(inner, id)
            }
            v::Pattern::PTuple(t) => {
                let items: Vec<v::Pattern> = t.items().collect();
                let inner = ty.without_none().clone();
                let tp = match &inner {
                    Type::Tuple(ts) if ts.len() == items.len() => {
                        let subs: Vec<TPat> = items
                            .iter()
                            .zip(ts)
                            .map(|(&item, t)| self.pattern(item, t, false))
                            .collect();
                        TPat {
                            kind: TPatKind::Ctor(Ctor::Tuple(items.len()), subs),
                            ty: inner.clone(),
                        }
                    }
                    Type::Error => return TPat::wild(ty.clone()),
                    _ => {
                        for &item in &items {
                            self.pattern(item, &Type::Error, false);
                        }
                        let what = format!("a tuple of {}", items.len());
                        self.pattern_mismatch(p, ty, &what);
                        return TPat::wild(ty.clone());
                    }
                };
                if ty.is_optional() {
                    wrap_some(tp, ty)
                } else {
                    tp
                }
            }
            v::Pattern::PList(l) => {
                let items = l.items().items();
                let inner = ty.without_none().clone();
                let Type::List(elem) = &inner else {
                    for item in items {
                        self.pattern(item, &Type::Error, false);
                    }
                    if !inner.is_error() {
                        self.pattern_mismatch(p, ty, "a list");
                    }
                    return TPat::wild(ty.clone());
                };
                // `[a, b, *rest]` is `Cons(a, Cons(b, rest))`.
                let mut tail = match l.rest().map(|r| r.name()) {
                    None => TPat {
                        kind: TPatKind::Ctor(Ctor::Nil, Vec::new()),
                        ty: inner.clone(),
                    },
                    Some(Some(name)) => match self.typed.res.bindings.get(&name.span()).copied() {
                        Some(id) => {
                            self.typed.local_types[id.0 as usize] = inner.clone();
                            TPat {
                                kind: TPatKind::Bind(id),
                                ty: inner.clone(),
                            }
                        }
                        None => TPat::wild(inner.clone()),
                    },
                    Some(None) => TPat::wild(inner.clone()),
                };
                let elems: Vec<TPat> = items.map(|item| self.pattern(item, elem, false)).collect();
                for head in elems.into_iter().rev() {
                    tail = TPat {
                        kind: TPatKind::Ctor(Ctor::Cons, vec![head, tail]),
                        ty: inner.clone(),
                    };
                }
                if ty.is_optional() {
                    wrap_some(tail, ty)
                } else {
                    tail
                }
            }
            v::Pattern::POr(o) => {
                let alts: Vec<v::Pattern> = o.alts().collect();
                let tps: Vec<TPat> = alts
                    .iter()
                    .map(|&a| self.pattern(a, ty, none_covered))
                    .collect();
                self.check_or_bindings(&alts, &tps);
                TPat {
                    kind: TPatKind::Or(tps),
                    ty: ty.clone(),
                }
            }
            v::Pattern::PNone(_) => {
                if matches!(ty, Type::Optional(_) | Type::None) {
                    TPat {
                        kind: TPatKind::Ctor(Ctor::None, Vec::new()),
                        ty: ty.clone(),
                    }
                } else {
                    if !ty.is_error() {
                        self.err(
                            Diagnostic::error(
                                p.span(),
                                format!("this value is never `None`: it is `{ty}`"),
                            )
                            .with_note("only a value of type `T | None` can be `None`"),
                        );
                    }
                    TPat::wild(ty.clone())
                }
            }
            v::Pattern::PLit(lit) => {
                let (lt, ctor, what) = match lit.value() {
                    v::Literal::Int(i) => {
                        (self.typed.int(), Some(Ctor::Int(int_value(i))), "an `int`")
                    }
                    v::Literal::Str(s) => (
                        self.typed.str(),
                        Some(Ctor::Str(s.text().to_string())),
                        "a `str`",
                    ),
                    v::Literal::Bool(b) => (
                        self.typed.bool(),
                        Some(Ctor::Bool(bool_value(b))),
                        "a `bool`",
                    ),
                    v::Literal::Float(_) => (self.typed.float(), None, "a `float`"),
                };
                let inner = ty.without_none();
                if inner.is_error() {
                    return TPat::wild(ty.clone());
                }
                let Some(ctor) = ctor else {
                    self.err(
                        Diagnostic::error(p.span(), "a `float` can't be used as a pattern")
                            .with_note("`float` values can't be compared for equality, because `nan == nan` is false; use a guard such as `case x if x > 0.0:`"),
                    );
                    return TPat::wild(ty.clone());
                };
                if *inner != lt {
                    self.pattern_mismatch(p, ty, what);
                    return TPat::wild(ty.clone());
                }
                let tp = TPat {
                    kind: TPatKind::Ctor(ctor, Vec::new()),
                    ty: inner.clone(),
                };
                if ty.is_optional() {
                    wrap_some(tp, ty)
                } else {
                    tp
                }
            }
            v::Pattern::PCtor(c) => {
                if let Some(ts) = c
                    .targs()
                    .map(|t| t.items().collect::<Vec<_>>())
                    .filter(|ts| !ts.is_empty())
                {
                    self.err(
                        Diagnostic::error(
                            ts[0].span().to(ts[ts.len() - 1].span()),
                            "type arguments are written only in an `except` pattern",
                        )
                        .with_note("in a `match`, the subject's type already fixes them"),
                    );
                }
                let inner = ty.without_none().clone();
                let args = c.args().map(|a| a.items().collect::<Vec<_>>());
                let tp = self.ctor_pattern(p, c.name(), args.as_deref(), &inner);
                if ty.is_optional() && !matches!(tp.kind, TPatKind::Wild) {
                    wrap_some(tp, ty)
                } else if ty.is_optional() {
                    TPat::wild(ty.clone())
                } else {
                    tp
                }
            }
        }
    }

    /// `pat as name`: `Draft as d` on `T | None` binds the `T`, and `Circle as
    /// c` on `Circle | Square` binds the `Circle`.
    fn bind_as(&mut self, inner: TPat, id: LocalId) -> TPat {
        match inner {
            TPat {
                kind: TPatKind::Ctor(c @ (Ctor::Some | Ctor::Member(_)), mut subs),
                ty,
            } if subs.len() == 1 => {
                let sub = self.bind_as(subs.remove(0), id);
                TPat {
                    kind: TPatKind::Ctor(c, vec![sub]),
                    ty,
                }
            }
            inner => {
                self.typed.local_types[id.0 as usize] = inner.ty.clone();
                TPat {
                    ty: inner.ty.clone(),
                    kind: TPatKind::As(Box::new(inner), id),
                }
            }
        }
    }

    /// A capitalized pattern against `A | B`: a member's name (`Circle(r)`,
    /// or `Shape` for a whole enum) or a case of a member enum.
    fn union_pattern(
        &mut self,
        p: v::Pattern,
        name: v::Name,
        args: Option<&[v::Parg]>,
        ty: &Type,
        members: &[Type],
    ) -> TPat {
        let n = &name.text();
        let named = members
            .iter()
            .position(|m| matches!(m, Type::Named(_, mname, _) if **mname == **n));
        let case_of = |this: &Self| -> Vec<usize> {
            members
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    matches!(m, Type::Named(id, ..)
                        if this.typed.enum_info(*id).is_some_and(|e| e.variants.iter().any(|v| v.name == *n)))
                })
                .map(|(i, _)| i)
                .collect()
        };
        let (i, sub) = if let Some(i) = named {
            let m = members[i].clone();
            let Type::Named(id, ..) = &m else {
                unreachable!()
            };
            let is_record = self.typed.record(*id).is_some();
            if is_record {
                (i, self.ctor_pattern(p, name, args, &m))
            } else {
                if args.is_some() {
                    self.err(
                        Diagnostic::error(
                            p.span(),
                            format!("`{n}` is matched by its cases, not by fields"),
                        )
                        .with_note(format!("write `{n} as x`, or a case of `{n}`")),
                    );
                }
                (i, TPat::wild(m))
            }
        } else {
            let cases = case_of(self);
            let Some(&i) = cases.first() else {
                self.err(
                    Diagnostic::error(
                        p.span(),
                        format!("`{n}` isn't a member of `{ty}` or a case of one"),
                    )
                    .with_primary_label(format!("can never match a `{ty}`")),
                );
                return TPat::wild(ty.clone());
            };
            if cases.len() > 1 {
                self.err(
                    Diagnostic::error(
                        name.span(),
                        format!("`{n}` is a case of more than one enum in `{ty}`"),
                    )
                    .with_note("match the enum first: `case Shape as s:` and then `match s:`"),
                );
                return TPat::wild(ty.clone());
            }
            let m = members[i].clone();
            (i, self.ctor_pattern(p, name, args, &m))
        };
        TPat {
            kind: TPatKind::Ctor(Ctor::Member(i), vec![sub]),
            ty: ty.clone(),
        }
    }

    pub(crate) fn pattern_mismatch(&mut self, p: v::Pattern, ty: &Type, what: &str) {
        self.err(
            Diagnostic::error(
                p.span(),
                format!("this pattern is {what}, but the value being matched is `{ty}`"),
            )
            .with_primary_label(format!("can never match {}", article(ty))),
        );
    }

    /// The names an or-pattern's alternatives bind must agree.
    pub(crate) fn check_or_bindings(&mut self, alts: &[v::Pattern], tps: &[TPat]) {
        fn binds(tp: &TPat, out: &mut Vec<(LocalId, Type)>) {
            match &tp.kind {
                TPatKind::Bind(id) | TPatKind::Rest(id) => out.push((*id, tp.ty.clone())),
                TPatKind::As(inner, id) => {
                    out.push((*id, tp.ty.clone()));
                    binds(inner, out);
                }
                TPatKind::Ctor(_, subs) | TPatKind::Or(subs) => {
                    for s in subs {
                        binds(s, out);
                    }
                }
                TPatKind::Wild => {}
            }
        }
        let mut sets: Vec<Vec<(LocalId, Type)>> = Vec::new();
        for tp in tps {
            let mut v = Vec::new();
            binds(tp, &mut v);
            v.sort_by_key(|(id, _)| id.0);
            sets.push(v);
        }
        let Some(first) = sets.first() else { return };
        for (alt, set) in alts.iter().zip(&sets).skip(1) {
            let ids = |s: &[(LocalId, Type)]| s.iter().map(|(i, _)| *i).collect::<Vec<_>>();
            if ids(set) != ids(first) {
                self.err(
                    Diagnostic::error(
                        alt.span(),
                        "every alternative of an or-pattern must bind the same names",
                    )
                    .with_note("bind the name in each alternative, or in none of them"),
                );
            } else if set != first {
                self.err(Diagnostic::error(
                    alt.span(),
                    "a name bound in an or-pattern must have the same type in every alternative",
                ));
            }
        }
    }

    /// A capitalized pattern: a case of the enum being matched, or the
    /// record being matched.
    pub(crate) fn ctor_pattern(
        &mut self,
        p: v::Pattern,
        name: v::Name,
        args: Option<&[v::Parg]>,
        ty: &Type,
    ) -> TPat {
        let n = &name.text();
        if let Type::Union(members) = ty {
            return self.union_pattern(p, name, args, ty, members);
        }
        let Type::Named(id, tname, targs) = ty else {
            if !ty.is_error() {
                self.err(
                    Diagnostic::error(
                        p.span(),
                        format!("`{n}` names an enum case or a record, but the value being matched is `{ty}`"),
                    )
                    .with_primary_label(format!("can never match {}", article(ty))),
                );
            }
            return TPat::wild(ty.clone());
        };
        let id = *id;
        let map = self.typed.types[id.0 as usize].instance(targs);
        let inst = |fields: &[FieldInfo]| -> Vec<FieldInfo> {
            fields
                .iter()
                .map(|f| FieldInfo {
                    ty: f.ty.subst(&map),
                    ..f.clone()
                })
                .collect()
        };
        if let Some(info) = self.typed.enum_info(id) {
            let Some(vi) = info.variants.iter().position(|v| v.name == *n) else {
                self.no_variant(id, name);
                return TPat::wild(ty.clone());
            };
            let mut variant = info.variants[vi].clone();
            variant.fields = inst(&variant.fields);
            self.typed
                .member_refs
                .insert(name.span(), MemberRef::Variant(id, vi));
            let full = format!("{tname}.{n}");
            let subs = if variant.broken {
                // Bind the names it mentions, with unknown types.
                for a in args.into_iter().flatten() {
                    self.pattern(a.pattern(), &Type::Error, false);
                }
                Vec::new()
            } else {
                self.payload_patterns(p, &full, &variant.fields, args, false)
            };
            return TPat {
                kind: TPatKind::Ctor(Ctor::Variant(id, vi), subs),
                ty: ty.clone(),
            };
        }
        if let Some(record) = self.typed.record(id).cloned() {
            if **tname != **n {
                self.err(
                    Diagnostic::error(
                        name.span(),
                        format!(
                            "`{n}` is not the type being matched, which is the record `{tname}`"
                        ),
                    )
                    .with_note(format!("write `{tname}(field=pattern, ...)`")),
                );
                return TPat::wild(ty.clone());
            }
            self.typed.type_refs.insert(name.span(), id);
            let fields = inst(&record.fields);
            for a in args.unwrap_or(&[]) {
                if let Some(kw) = a.name() {
                    let private = record
                        .fields
                        .iter()
                        .any(|f| f.name == kw.text() && f.private);
                    if private && !self.in_file_of(id, kw.span()) {
                        self.private_member(id, kw, "field");
                    }
                }
            }
            let subs = self.payload_patterns(p, tname, &fields, args, true);
            return TPat {
                kind: TPatKind::Ctor(Ctor::Record(id), subs),
                ty: ty.clone(),
            };
        }
        if self.typed.wrapped_base(id).is_some() {
            self.err(
                Diagnostic::error(
                    p.span(),
                    format!("`{tname}` wraps one value, so it has no pattern"),
                )
                .with_note("match on its `.value` instead"),
            );
            return TPat::wild(ty.clone());
        }
        self.err(
            Diagnostic::error(
                p.span(),
                format!(
                    "`{n}` names an enum case or a record, but the value being matched is `{ty}`"
                ),
            )
            .with_primary_label(format!("can never match {}", article(ty))),
        );
        TPat::wild(ty.clone())
    }

    /// The sub-patterns of a constructor pattern, one per field in
    /// declaration order, from positional and named arguments.
    /// `named_only`: a record, whose patterns name every field they use.
    pub(crate) fn payload_patterns(
        &mut self,
        p: v::Pattern,
        what: &str,
        fields: &[FieldInfo],
        args: Option<&[v::Parg]>,
        named_only: bool,
    ) -> Vec<TPat> {
        let mut subs: Vec<Option<TPat>> = vec![None; fields.len()];
        let args = match args {
            Some(a) => a,
            None if fields.is_empty() || named_only => &[],
            None => {
                let wilds: Vec<String> = fields.iter().map(|_| "_".to_string()).collect();
                self.err(
                    Diagnostic::error(
                        p.span(),
                        format!("`{what}` has a payload, so its pattern needs parentheses"),
                    )
                    .with_note(format!(
                        "write `{}({})`, naming each field or using `_` to ignore it",
                        what.rsplit('.').next().unwrap_or(what),
                        wilds.join(", ")
                    )),
                );
                return fields.iter().map(|f| TPat::wild(f.ty.clone())).collect();
            }
        };
        if fields.is_empty() && !named_only && !args.is_empty() {
            self.err(
                Diagnostic::error(
                    p.span(),
                    format!("`{what}` has no payload, so its pattern takes no arguments"),
                )
                .with_note(format!(
                    "write `{}`",
                    what.rsplit('.').next().unwrap_or(what)
                )),
            );
            return Vec::new();
        }
        let mut positional = 0usize;
        let mut used_named = false;
        for a in args {
            let (i, field) = match a.name() {
                None => {
                    if named_only {
                        self.err(
                            Diagnostic::error(
                                a.span(),
                                format!("a pattern for the record `{what}` names its fields"),
                            )
                            .with_note("write `field=pattern`, as in `Invoice(state=Draft)`"),
                        );
                        continue;
                    }
                    let i = positional;
                    positional += 1;
                    match fields.get(i) {
                        Some(f) => (i, f),
                        None => {
                            if i == fields.len() {
                                self.err(Diagnostic::error(
                                    a.span(),
                                    format!(
                                        "`{what}` has {} field{}, but this pattern has more",
                                        fields.len(),
                                        if fields.len() == 1 { "" } else { "s" }
                                    ),
                                ));
                            }
                            continue;
                        }
                    }
                }
                Some(kw) => {
                    used_named = true;
                    match fields.iter().position(|f| f.name == kw.text()) {
                        Some(i) => (i, &fields[i]),
                        None => {
                            let mut d = Diagnostic::error(
                                kw.span(),
                                format!("`{what}` has no field named `{}`", kw.text()),
                            );
                            if let Some(s) =
                                did_you_mean(kw.text(), fields.iter().map(|f| f.name.as_str()))
                            {
                                d = d.with_note(format!("did you mean `{s}`?"));
                            }
                            self.err(d);
                            continue;
                        }
                    }
                }
            };
            if subs[i].is_some() {
                self.err(Diagnostic::error(
                    a.span(),
                    format!("field `{}` is matched twice", field.name),
                ));
                continue;
            }
            let ft = field.ty.clone();
            subs[i] = Some(self.pattern(a.pattern(), &ft, false));
        }
        if !named_only
            && !used_named
            && args.iter().all(|a| a.name().is_none())
            && positional < fields.len()
            && !fields.is_empty()
        {
            let missing: Vec<String> = fields[positional..]
                .iter()
                .map(|f| format!("`{}`", f.name))
                .collect();
            self.err(
                Diagnostic::error(
                    p.span(),
                    format!(
                        "`{what}` has {} field{}, but this pattern has {positional}",
                        fields.len(),
                        if fields.len() == 1 { "" } else { "s" }
                    ),
                )
                .with_note(format!(
                    "list every field, using `_` to ignore one; missing {}",
                    missing.join(", ")
                )),
            );
        }
        subs.into_iter()
            .zip(fields)
            .map(|(s, f)| s.unwrap_or_else(|| TPat::wild(f.ty.clone())))
            .collect()
    }
}

/// The type of the values of the union `ty` (or `ty` with `| None`) that the
/// unguarded `rows` don't handle yet, when they handle some.
fn union_rest(env: &exhaust::Env, rows: &[Vec<P>], ty: &Type) -> Option<Type> {
    let (members, optional) = match ty {
        Type::Union(ms) => (ms, false),
        Type::Optional(inner) => match &**inner {
            Type::Union(ms) => (ms, true),
            _ => return None,
        },
        _ => return None,
    };
    let wrap = |p: P| {
        if optional {
            P::Ctor(Ctor::Some, vec![p])
        } else {
            p
        }
    };
    let left_over = |p: P| exhaust::useful(env, rows, &[p], std::slice::from_ref(ty));
    let mut left: Vec<Type> = (0..members.len())
        .filter(|&i| left_over(wrap(P::Ctor(Ctor::Member(i), vec![P::Wild]))))
        .map(|i| members[i].clone())
        .collect();
    let none_left = optional && left_over(P::Ctor(Ctor::None, Vec::new()));
    if (left.len() == members.len() && (!optional || none_left)) || (left.is_empty() && !none_left)
    {
        return None;
    }
    if none_left {
        left.push(Type::None);
    }
    Some(union_of(left))
}
