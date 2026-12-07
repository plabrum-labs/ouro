use super::*;

impl Checker<'_> {
    // ----- type declarations ----------------------------------------------

    /// Build [`Typed::types`]: expand aliases, lower wrapped types and record
    /// fields, then check `implements Eq` and self-containing records.
    pub(crate) fn types(&mut self) {
        let module = self.module;
        let count = self.typed.res.type_decls.len();
        for i in 0..count {
            let decl = self.typed.res.type_decl(module, DefId(i as u32));
            let kind = self
                .model_type_kind(DefId(i as u32))
                .unwrap_or(match decl.head {
                    DeclHead::Record => TypeKind::Record(RecordInfo::default()),
                    DeclHead::Enum => TypeKind::Enum(EnumInfo::default()),
                    DeclHead::Contract => TypeKind::Contract(ContractInfo::default()),
                    DeclHead::Module | DeclHead::Posting => TypeKind::Impl(ImplInfo::default()),
                    _ => TypeKind::Alias {
                        target: Type::Error,
                    },
                });
            let params = self.declare_tparams(decl, true);
            // The id type of a model is named by the model's `id` field.
            let (name, span) = match (
                self.typed.res.model_types.get(&DefId(i as u32)),
                crate::constructs::orm::resolve::model_id_type(decl),
            ) {
                (Some(crate::pipeline::sema::resolve::ModelRole::Id { .. }), Some(id)) => {
                    (id.name, id.span)
                }
                _ => (decl.name.name.clone(), decl.name.span),
            };
            self.typed.types.push(TypeInfo {
                name,
                span,
                kind,
                params,
            });
        }
        self.alias_state = vec![AliasState::Todo; count];
        for i in 0..count {
            if let TypeKind::Alias { .. } = self.typed.types[i].kind {
                self.alias_target(DefId(i as u32));
            }
        }
        for i in 0..count {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            if let (DeclHead::Record, Some(v)) = (decl.head, &decl.value) {
                let base = self.lower(v, decl.header_error);
                self.typed.types[i].kind = TypeKind::Record(RecordInfo {
                    base: Some(base),
                    ..RecordInfo::default()
                });
            }
        }
        // A record that wraps a value erases to it, so one defined in terms
        // of itself would have no representation.
        for i in 0..count {
            let id = DefId(i as u32);
            let Some(base) = self.typed.wrapped_base(id).cloned() else {
                continue;
            };
            if self.wraps(&base, id, &mut Vec::new()) {
                let info = &self.typed.types[i];
                self.err(
                    Diagnostic::error(
                        info.span,
                        format!("the record `{}` is defined in terms of itself", info.name),
                    )
                    .with_note("a record that wraps a value has the same representation as that value, so the value's type can't contain the record"),
                );
                self.typed.types[i].kind = TypeKind::Record(RecordInfo {
                    base: Some(Type::Error),
                    ..RecordInfo::default()
                });
            }
        }
        let mut members: HashMap<(usize, usize), FuncId> = HashMap::new();
        for (i, loc) in self.typed.res.func_locs.iter().enumerate() {
            if let Some(m) = loc.member {
                members.insert((loc.decl, m), FuncId(i as u32));
            }
        }
        for i in 0..count {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            let tmark = self.tparams.len();
            let params = self.typed.types[i].params.clone();
            self.push_tparams(&params);
            if decl.head == DeclHead::Record {
                let base = self.typed.wrapped_base(id).cloned();
                let mut info = self.record_info(decl, self.typed.res.type_decls[i], &members);
                info.base = base;
                self.typed.types[i].kind = TypeKind::Record(info);
            } else if decl.head == DeclHead::Enum {
                let info = self.enum_info(decl, self.typed.res.type_decls[i], &members);
                self.typed.types[i].kind = TypeKind::Enum(info);
            } else if decl.head == DeclHead::Contract {
                let info = self.contract_info(decl, self.typed.res.type_decls[i], &members);
                self.typed.types[i].kind = TypeKind::Contract(info);
            } else if matches!(decl.head, DeclHead::Module | DeclHead::Posting) {
                let info = self.impl_info(decl, self.typed.res.type_decls[i], &members);
                self.typed.types[i].kind = TypeKind::Impl(info);
            }
            self.tparams.truncate(tmark);
            self.check_params_used(i);
            if !decl.header_error {
                self.check_capitalized(&decl.name, "type name");
            }
        }
        self.models();
        for i in 0..count {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            match decl.head {
                DeclHead::Record => {
                    self.check_eq(id, decl);
                    self.check_size(id);
                    self.check_json(id, decl);
                }
                DeclHead::Enum => {
                    self.check_enum_eq(id, decl);
                    self.check_json(id, decl);
                }
                _ => {}
            }
        }
    }

    /// Give each generic parameter of `decl` an id and check its bound.
    /// `is_type`: a type declaration, whose parameters are `Eq` when the
    /// type's own `Eq` is conditional on them.
    pub(crate) fn declare_tparams(&mut self, decl: &Decl, is_type: bool) -> Vec<TypeParamInfo> {
        let mut out: Vec<TypeParamInfo> = Vec::new();
        for p in &decl.type_params {
            if let Some(first) = out.iter().find(|o| o.name == p.name.name) {
                let first = first.span;
                self.err(
                    Diagnostic::error(
                        p.name.span,
                        format!("the type parameter `{}` is declared twice", p.name.name),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            let mut eq = false;
            let mut ord = false;
            let mut contract = None;
            if let Some(b) = &p.bound {
                match &b.kind {
                    TypeExprKind::Name { name, args } if name.name == "Eq" && args.is_empty() => {
                        eq = true;
                    }
                    TypeExprKind::Name { name, args } if name.name == "Ord" && args.is_empty() => {
                        ord = true;
                    }
                    TypeExprKind::Error => {}
                    _ if self.type_contract_named(b).is_some() => {
                        contract = self.type_contract_named(b);
                    }
                    _ => self.err(
                        Diagnostic::error(
                            b.span,
                            "the only bounds that exist are `Eq`, `Ord` and contracts for types",
                        )
                        .with_note(format!("write `{0}: Eq` or `{0}: Ord`", p.name.name)),
                    ),
                }
                if is_type {
                    self.err(
                        Diagnostic::error(
                            b.span,
                            "a type parameter of a record or enum can't have a bound",
                        )
                        .with_note(
                            "`Eq` on a generic type is conditional: `Page[T]` is `Eq` when `T` is",
                        ),
                    );
                    eq = false;
                    ord = false;
                    contract = None;
                }
            }
            let id = TypeParamId(self.next_param);
            self.next_param += 1;
            if eq || is_type {
                self.typed.param_eq.insert(id);
            }
            if ord {
                self.typed.param_ord.insert(id);
            }
            if let Some(c) = contract {
                self.typed.param_contracts.entry(id).or_default().push(c);
            }
            if is_type && decl.head == DeclHead::Record {
                for target in decl.relation.iter().flat_map(|r| r.targets()) {
                    if let Some(c) = self.type_contract_named(target) {
                        self.typed.param_contracts.entry(id).or_default().push(c);
                    }
                }
            }
            out.push(TypeParamInfo {
                id,
                name: p.name.name.clone(),
                span: p.name.span,
                eq,
                ord,
            });
        }
        out
    }

    /// Every type parameter of a record or enum must appear in a field.
    pub(crate) fn check_params_used(&mut self, i: usize) {
        let info = &self.typed.types[i];
        let field_types: Vec<&Type> = match &info.kind {
            TypeKind::Record(r) => r.fields.iter().map(|f| &f.ty).collect(),
            TypeKind::Enum(e) => e
                .variants
                .iter()
                .flat_map(|v| v.fields.iter().map(|f| &f.ty))
                .collect(),
            _ => return,
        };
        let unused: Vec<(String, Span)> = info
            .params
            .iter()
            .filter(|p| !field_types.iter().any(|t| t.mentions(p.id)))
            .map(|p| (p.name.clone(), p.span))
            .collect();
        let kind = if matches!(info.kind, TypeKind::Record(_)) {
            "field"
        } else {
            "case payload"
        };
        for (name, span) in unused {
            self.err(
                Diagnostic::error(span, format!("the type parameter `{name}` is never used"))
                    .with_note(format!(
                        "a generic type's parameters must appear in a {kind}, as in `value: {name}`"
                    )),
            );
        }
    }

    /// Bring `params` into scope for annotations.
    pub(crate) fn push_tparams(&mut self, params: &[TypeParamInfo]) {
        for p in params {
            self.tparams
                .push((p.name.clone(), Type::Param(p.id, p.name.as_str().into())));
        }
    }

    /// Whether `t`, with wrapping records looked through, contains the
    /// wrapping record `target`.
    pub(crate) fn wraps(&self, t: &Type, target: DefId, seen: &mut Vec<DefId>) -> bool {
        match t {
            Type::Named(id, ..) => {
                if *id == target {
                    return true;
                }
                match self.typed.wrapped_base(*id) {
                    Some(base) if !seen.contains(id) => {
                        seen.push(*id);
                        self.wraps(base, target, seen)
                    }
                    _ => false,
                }
            }
            Type::Optional(inner) | Type::List(inner) => self.wraps(inner, target, seen),
            Type::Tuple(ts) => ts.iter().any(|t| self.wraps(t, target, seen)),
            _ => false,
        }
    }

    /// What the declaration says it implements: whether `Eq`, the
    /// `Invalid` record if `Checked`, and the `Json` contract if `Json`. Only a record may be `Checked`, and
    /// only where `from checks import Checked` is in scope. Anything else is
    /// reported.
    pub(crate) fn relation(
        &mut self,
        decl: &Decl,
        noun: &str,
    ) -> (bool, Option<DefId>, Option<DefId>) {
        let Some(rel) = &decl.relation else {
            return (false, None, None);
        };
        let Some(target) = self.builtin_relation(rel, noun) else {
            return (false, None, None);
        };
        let is_record = noun == "record";
        match &target.kind {
            TypeExprKind::Name { name, args } if name.name == "Eq" && args.is_empty() => {
                (true, None, None)
            }
            TypeExprKind::Name { name, args }
                if is_record && name.name == "Checked" && args.is_empty() =>
            {
                let m = self.typed.res.module_of_file(target.span.file);
                let invalid = self.typed.res.scopes[m].checked;
                if invalid.is_none() {
                    self.err(
                        Diagnostic::error(target.span, "`Checked` isn't available in this file")
                            .with_note("add `from checks import Checked`"),
                    );
                }
                (false, invalid, None)
            }
            // `Json`: the field rules are in `constructs/json/check.rs`.
            TypeExprKind::Name { name, args } if name.name == "Json" && args.is_empty() => {
                let m = self.typed.res.module_of_file(target.span.file);
                let json = self.typed.res.scopes[m].json;
                if json.is_none() {
                    self.err(
                        Diagnostic::error(target.span, "`Json` isn't available in this file")
                            .with_note("add `from json import Json`"),
                    );
                }
                (false, None, json)
            }
            TypeExprKind::Error => (false, None, None),
            _ => {
                let article = if noun == "enum" { "an" } else { "a" };
                let only = if is_record {
                    "`Eq` or `Checked`"
                } else {
                    "`Eq`"
                };
                let mut d = Diagnostic::error(
                    target.span,
                    format!("{article} {noun} can only implement {only} for now"),
                );
                if matches!(&target.kind, TypeExprKind::Name { name, .. } if name.name == "Ord" || name.name == "Hash")
                {
                    d = d.with_note(format!(
                        "ordering and hashing aren't generated for {noun}s yet"
                    ));
                }
                self.err(d);
                (false, None, None)
            }
        }
    }

    /// Type names and enum cases start with a capital letter: in a pattern,
    /// a capitalized name is a constructor and a lowercase one binds.
    pub(crate) fn check_capitalized(&mut self, ident: &Ident, what: &str) {
        let n = &ident.name;
        if n.starts_with(|c: char| c.is_uppercase()) {
            return;
        }
        let mut chars = n.chars();
        let capital: String = match chars.next() {
            Some(c) => c.to_uppercase().chain(chars).collect(),
            None => return,
        };
        let note = if what == "enum case" {
            format!("in a pattern, a capitalized name is a case and a lowercase name binds a value, so `{n}` would be read as a binding; write `{capital}`")
        } else {
            format!("user-defined types are capitalized, as in `{capital}`")
        };
        self.err(
            Diagnostic::error(
                ident.span,
                format!("the {what} `{n}` must start with a capital letter"),
            )
            .with_note(note),
        );
    }

    /// `implements Eq` needs every field to be `Eq`.
    pub(crate) fn check_eq(&mut self, id: DefId, decl: &Decl) {
        let Some(rel) = &decl.relation else { return };
        let Some(info) = self.typed.any_record(id) else {
            return;
        };
        if !info.eq {
            return;
        }
        let name = &decl.name.name;
        // A record that wraps a value is `Eq` when the value is.
        if let Some(base) = &info.base {
            if !self.typed.is_eq(base) {
                let mut d = Diagnostic::error(
                    rel.span,
                    format!("`{name}` can't implement `Eq`, because `{base}` isn't `Eq`"),
                );
                if base.without_none() == &Type::Float {
                    d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                }
                self.err(d);
            }
            return;
        }
        let bad: Vec<FieldInfo> = info
            .fields
            .iter()
            .filter(|f| !self.typed.is_eq(&f.ty))
            .cloned()
            .collect();
        for f in bad {
            let mut d = Diagnostic::error(
                rel.span,
                format!(
                    "`{name}` can't implement `Eq`, because field `{}` isn't `Eq`",
                    f.name
                ),
            )
            .with_label(f.span, format!("`{}` is `{}`", f.name, f.ty));
            let inner = f.ty.without_none();
            match inner {
                Type::Float => {
                    d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                }
                _ if contains_fn(&f.ty) => {
                    d = d.with_note(FN_EQ_NOTE);
                }
                Type::Named(r, rn, ..) if self.typed.record(*r).is_some() => {
                    d = d.with_note(format!(
                        "`{rn}` doesn't implement `Eq`; declare it as `record {rn} implements Eq:`"
                    ));
                }
                _ => {}
            }
            self.err(d);
        }
    }

    /// A generic record or enum used with an optional type argument where
    /// one of its fields is `T | None` (`P[int | None]` with
    /// `first: T | None`): Ouro flattens the field to `int | None`, but the
    /// generated code can't, so the type is rejected where it is written.
    pub(crate) fn nested_optionals(&mut self) {
        let mut seen: HashSet<String> = HashSet::new();
        let mut found: Vec<(Span, Type)> = Vec::new();
        for (&span, t) in &self.typed.expr_types {
            found.push((span, t.clone()));
        }
        for (i, t) in self.typed.local_types.iter().enumerate() {
            found.push((self.typed.res.locals[i].span, t.clone()));
        }
        for sig in self.typed.sigs.iter().flatten() {
            for p in &sig.params {
                if let Some(span) = p.span {
                    found.push((span, p.ty.clone()));
                }
            }
        }
        for info in &self.typed.types {
            if let TypeKind::Impl(i) = &info.kind {
                if let Some(c) = i.contract {
                    let name = self.typed.types[c.0 as usize].name.as_str().into();
                    found.push((info.span, Type::Named(c, name, i.args.clone())));
                }
            }
            let fields = match &info.kind {
                TypeKind::Record(r) => r.fields.iter().collect::<Vec<_>>(),
                TypeKind::Enum(e) => e.variants.iter().flat_map(|v| &v.fields).collect(),
                _ => continue,
            };
            for f in fields {
                found.push((f.span, f.ty.clone()));
            }
        }
        found.sort_by_key(|(s, _)| (s.file.0, s.start));
        for (span, t) in found {
            let Some((name, bad)) = self.nests(&t) else {
                continue;
            };
            if seen.insert(name.clone()) && !self.diags.iter().any(|d| d.span == span) {
                self.err(
                    Diagnostic::error(span, format!("`{name}` would hold an optional inside an optional"))
                        .with_label(bad.1, format!("`{}` is `{}`", bad.0, bad.2))
                        .with_note("`T | None` flattens, so a field of that type can't be stored when `T` is itself optional; use a type argument that isn't optional, or make the field `T`"),
                );
            }
        }
    }

    /// The first generic record or enum inside `t` whose field `T | None` is
    /// instantiated with an optional `T`: its shown type, and the field's
    /// name, span and declared type.
    pub(crate) fn nests(&self, t: &Type) -> Option<(String, (String, Span, Type))> {
        match t {
            Type::Optional(i) | Type::List(i) => self.nests(i),
            Type::Tuple(ts) => ts.iter().find_map(|t| self.nests(t)),
            Type::Fn { params, ret, .. } => {
                params.iter().chain([&**ret]).find_map(|t| self.nests(t))
            }
            Type::Named(id, _, args) => {
                if let Some(found) = args.iter().find_map(|a| self.nests(a)) {
                    return Some(found);
                }
                if args.is_empty() {
                    return None;
                }
                let map = self.typed.types[id.0 as usize].instance(args);
                if let Some(c) = self.typed.contract(*id) {
                    for h in &c.hooks {
                        let Some(sig) = &self.typed.sigs[h.func.0 as usize] else {
                            continue;
                        };
                        let bad = sig
                            .params
                            .iter()
                            .find(|p| p.ty.collapses(&map))
                            .map(|p| {
                                (
                                    p.name.clone(),
                                    p.span.unwrap_or(
                                        self.typed.res.func_decl(self.module, h.func).name.span,
                                    ),
                                    p.ty.clone(),
                                )
                            })
                            .or_else(|| {
                                sig.ret.collapses(&map).then(|| {
                                    (
                                        h.name.clone(),
                                        self.typed.res.func_decl(self.module, h.func).name.span,
                                        sig.ret.clone(),
                                    )
                                })
                            });
                        if let Some(bad) = bad {
                            return Some((t.to_string(), bad));
                        }
                    }
                    return None;
                }
                let fields: Vec<&FieldInfo> = if let Some(r) = self.typed.record(*id) {
                    r.fields.iter().collect()
                } else {
                    let e = self.typed.enum_info(*id)?;
                    e.variants.iter().flat_map(|v| &v.fields).collect()
                };
                fields
                    .into_iter()
                    .find(|f| f.ty.collapses(&map))
                    .map(|f| (t.to_string(), (f.name.clone(), f.span, f.ty.clone())))
            }
            _ => None,
        }
    }

    /// Top-level values that depend on themselves through a method, a
    /// property or a contract hook. Name-based edges (functions, values)
    /// were checked by the resolver; the type checker knows what `x.m()`,
    /// `x.p` and `rule.hook()` refer to. A hook called through a contract
    /// value could be any implementation of it, so each counts.
    pub(crate) fn member_value_cycles(&mut self, module: &Module) {
        let res = &self.typed.res;
        let n = res.func_locs.len();
        // Innermost declaration containing a span.
        let owner = |span: Span| -> Option<FuncId> {
            (0..n)
                .map(|i| FuncId(i as u32))
                .filter(|&f| {
                    let d = res.func_decl(module, f).span;
                    d.file == span.file && d.start <= span.start && span.end <= d.end
                })
                .min_by_key(|&f| {
                    let d = res.func_decl(module, f).span;
                    d.end - d.start
                })
        };
        // Required or default hook -> every implementation of that hook.
        let mut implementations: HashMap<FuncId, Vec<FuncId>> = HashMap::new();
        for (ci, info) in self.typed.types.iter().enumerate() {
            let TypeKind::Contract(c) = &info.kind else {
                continue;
            };
            for h in &c.hooks {
                let impls = self.typed.types.iter().filter_map(|t| match &t.kind {
                    TypeKind::Impl(i) if i.contract == Some(DefId(ci as u32)) => i
                        .funcs
                        .iter()
                        .find(|(name, _)| *name == h.name)
                        .map(|&(_, f)| f),
                    _ => None,
                });
                implementations.entry(h.func).or_default().extend(impls);
            }
        }
        let mut targets: Vec<(Span, FuncId)> = Vec::new();
        for (&span, m) in &self.typed.member_refs {
            if let MemberRef::Func(f) = m {
                targets.push((span, *f));
            }
        }
        for (&span, a) in &self.typed.accesses {
            if let Access::Property(f) = a {
                targets.push((span, *f));
            }
        }
        let mut extra: Vec<(FuncId, FuncId, Span)> = Vec::new();
        for (span, f) in targets {
            let Some(from) = owner(span) else { continue };
            extra.push((from, f, span));
            for &g in implementations.get(&f).into_iter().flatten() {
                extra.push((from, g, span));
            }
        }
        let known = res.edges.clone();
        let all: Vec<_> = known.iter().copied().chain(extra).collect();
        let d = crate::pipeline::sema::resolve::value_cycle_diagnostics(res, module, &all, &known);
        self.diags.extend(d);
    }
}
