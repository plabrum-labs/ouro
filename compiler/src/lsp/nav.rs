//! Hover and go-to-definition: what the name under the cursor is, its type,
//! and where it is bound.
//!
//! The name under the cursor is one of:
//! - a name use (`x`, `f` in `f(1)`), resolved by name resolution;
//! - a binding: a parameter, the target of `x = e`, or the name a
//!   comprehension's `for` binds;
//! - a function's name in its `def`;
//! - a keyword argument's name (`b` in `f(b=1)`), which refers to the
//!   called function's parameter.
//!
//! Everything comes from the checker's tables, so it works on files with
//! errors: whatever parsed and resolved can be navigated.

use crate::sema::check::{MemberRef, TypeKind};
use crate::sema::resolve::{FuncId, Item, Res};
use crate::sema::types::{DefId, Type};
use crate::span::{FileId, Span};
use crate::syntax::ast::*;
use crate::Analysis;

/// What is under the cursor.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// The name's span.
    pub span: Span,
    /// What hover shows, in Ouro syntax (`x: int | None`,
    /// `def f(a: int) -> bool`, `record Invoice implements Eq`), when
    /// anything is known.
    pub hover: Option<String>,
    /// Where the name is bound or declared (possibly in another file).
    pub definition: Option<Span>,
}

/// Every declaration in the module: top-level ones, and the members of
/// records.
fn all_decls(module: &Module) -> impl Iterator<Item = &Decl> {
    let own = || {
        module
            .decls
            .iter()
            .filter(|d| d.span.file != crate::sema::modules::PRELUDE_FILE)
    };
    own().chain(own().flat_map(|d| {
        d.members.iter().filter_map(|m| match m {
            Member::Decl(d) => Some(d),
            Member::Field(_) | Member::Const(_) => None,
        })
    }))
}

/// The name at byte offset `pos`, if any. A cursor just past the end of a
/// name counts as on it, as editors place the cursor between characters.
pub fn at(a: &Analysis, file: FileId, pos: usize) -> Option<Found> {
    let mut names: Vec<Span> = Vec::new();
    let res = &a.typed.res;
    names.extend(res.uses.keys());
    names.extend(res.bindings.keys());
    names.extend(all_decls(&a.module).map(|d| d.name.span));
    names.extend(
        a.module
            .decls
            .iter()
            .filter(|d| d.span.file != crate::sema::modules::PRELUDE_FILE)
            .flat_map(|d| {
                d.members.iter().filter_map(|m| match m {
                    Member::Field(f) => Some(f.name.span),
                    Member::Const(c) => Some(c.name.span),
                    Member::Decl(_) => None,
                })
            }),
    );
    // The cases of enums and their payload fields, at their declarations.
    for info in a.typed.types.iter() {
        if let TypeKind::Enum(e) = &info.kind {
            if info.span.file == crate::sema::modules::PRELUDE_FILE {
                continue;
            }
            for v in &e.variants {
                names.push(v.span);
                names.extend(v.fields.iter().map(|f| f.span));
            }
        }
    }
    names.extend(a.typed.type_refs.keys());
    names.extend(a.typed.member_refs.keys());
    // `X.descriptor` of a `posting X`: the whole expression.
    names.extend(a.typed.accesses.iter().filter_map(|(s, acc)| {
        matches!(acc, crate::sema::check::Access::Descriptor(_)).then_some(*s)
    }));
    names.extend(
        a.typed
            .accesses
            .iter()
            .filter_map(|(s, acc)| date_field(*s, acc).map(|f| f.0)),
    );
    let kwargs = keyword_args(&a.module);
    names.extend(kwargs.iter().map(|k| k.name));
    let imported = import_names(a);
    names.extend(imported.iter().map(|(s, _)| *s));
    names.retain(|s| s.file == file);
    let span = names
        .iter()
        .find(|s| s.start <= pos && pos < s.end)
        .or_else(|| names.iter().find(|s| s.end == pos && !s.is_empty()))
        .copied()?;
    let mut found = describe(a, span, &kwargs);
    // A call that can raise says so under the signature.
    if let (Some(h), Some(raises)) = (&mut found.hover, a.typed.raising_callees.get(&span)) {
        h.push_str(&format!("\n\ncan raise {}", error_names(a, raises)));
    }
    Some(found)
}

/// The spans of the callee names of the calls in `file` that can raise,
/// in source order: what the editor highlights.
pub fn raising_callees(a: &Analysis, file: FileId) -> Vec<Span> {
    let mut spans: Vec<Span> = a
        .typed
        .raising_callees
        .keys()
        .filter(|s| s.file == file && !s.is_empty())
        .copied()
        .collect();
    spans.sort_by_key(|s| (s.start, s.end));
    spans
}

/// `A | B`: the names of error types.
fn error_names(_a: &Analysis, raises: &[Type]) -> String {
    let names: Vec<String> = raises.iter().map(|t| t.to_string()).collect();
    names.join(" | ")
}

/// What an import line names.
enum Imported {
    /// A name of `from m import name`.
    Item(Item),
    /// A module path: its dotted name, and its file.
    Module(String, FileId),
    /// A name of a built-in module (`from math import exp`).
    Builtin(crate::sema::resolve::Builtin),
}

/// Every name an `import` or `from ... import` line brings in, and every
/// module path on those lines, with what each refers to.
fn import_names(a: &Analysis) -> Vec<(Span, Imported)> {
    let res = &a.typed.res;
    let mut out = Vec::new();
    for m in &res.modules {
        for li in &m.imports {
            let (ImportKind::Module(path) | ImportKind::From { path, .. }) = &li.import.kind;
            let Some(t) = li.target else {
                if let ImportKind::From { names, .. } = &li.import.kind {
                    for n in names {
                        if let Some(b) =
                            crate::sema::resolve::Builtin::in_module(&path.dotted(), &n.name)
                        {
                            out.push((n.span, Imported::Builtin(b)));
                        }
                    }
                }
                continue;
            };
            let target = &res.modules[t];
            out.push((path.span, Imported::Module(path.dotted(), target.file)));
            if let ImportKind::From { names, .. } = &li.import.kind {
                for n in names {
                    if let Some(&item) = res.scopes[t].own.get(&n.name) {
                        out.push((n.span, Imported::Item(item)));
                    }
                }
            }
        }
    }
    out
}

/// The field name span (and text) of a `Date` access `d.weekday`: the access
/// spans the whole expression, and the name is its tail.
fn date_field(s: Span, acc: &crate::sema::check::Access) -> Option<(Span, &'static str)> {
    use crate::sema::check::{Access, DatePart};
    let Access::Date(part) = acc else { return None };
    let name = match part {
        DatePart::Year => "year",
        DatePart::Month => "month",
        DatePart::Day => "day",
        DatePart::Weekday => "weekday",
    };
    let start = s.end.checked_sub(name.len())?;
    Some((Span { start, ..s }, name))
}

fn describe(a: &Analysis, span: Span, kwargs: &[KwArg]) -> Found {
    let res = &a.typed.res;
    let found = |hover, definition| Found {
        span,
        hover,
        definition,
    };
    if let Some((_, what)) = import_names(a).into_iter().find(|(s, _)| *s == span) {
        return match what {
            Imported::Item(Item::Func(f) | Item::Value(f)) => func(a, f, span),
            Imported::Item(Item::Type(t)) => type_decl(a, t, span),
            Imported::Builtin(b) => found(Some(super::builtins::builtin_hover(b)), None),
            Imported::Module(name, file) => {
                found(Some(format!("module {name}")), Some(Span::point(file, 0)))
            }
        };
    }
    if let Some(&r) = res.uses.get(&span) {
        return match r {
            Res::Local(id) => {
                let local = res.local(id);
                // A narrowed use has its narrowed type here.
                let ty = a
                    .typed
                    .expr_types
                    .get(&span)
                    .filter(|t| !t.is_error())
                    .unwrap_or(&a.typed.local_types[id.0 as usize]);
                found(binding(&local.name, ty), Some(local.span))
            }
            Res::Func(f) | Res::Value(f) => func(a, f, span),
            Res::Type(t) => type_decl(a, t, span),
            Res::Ctor(t, i) => member(a, MemberRef::Variant(t, i), span),
            Res::Builtin(b) => found(Some(super::builtins::builtin_hover(b)), None),
        };
    }
    if let Some(&id) = res.bindings.get(&span) {
        let local = res.local(id);
        return found(
            binding(&local.name, &a.typed.local_types[id.0 as usize]),
            Some(local.span),
        );
    }
    if let Some(&t) = a.typed.type_refs.get(&span) {
        return type_decl(a, t, span);
    }
    if let Some(&crate::sema::check::Access::Descriptor(imp)) = a.typed.accesses.get(&span) {
        let info = &a.typed.types[imp.0 as usize];
        return found(
            Some(format!("posting {}: its descriptor", info.name)),
            Some(info.span),
        );
    }
    for (s, acc) in a.typed.accesses.iter() {
        if let Some((fs, name)) = date_field(*s, acc) {
            if fs == span {
                return found(super::builtins::date_field_hover(name), None);
            }
        }
    }
    if let Some(f) = hook_of_contract(a, span) {
        return f;
    }
    if let Some(&m) = a.typed.member_refs.get(&span) {
        return member(a, m, span);
    }
    // A declaration's own name.
    if let Some(f) = (0..res.func_locs.len())
        .map(|f| FuncId(f as u32))
        .find(|&f| res.func_decl(&a.module, f).name.span == span)
    {
        return func(a, f, span);
    }
    if let Some(t) = a.typed.types.iter().position(|t| t.span == span) {
        return type_decl(a, DefId(t as u32), span);
    }
    for (t, info) in a.typed.types.iter().enumerate() {
        if let TypeKind::Record(r) = &info.kind {
            if let Some(i) = r.fields.iter().position(|f| f.span == span) {
                return member(a, MemberRef::Field(DefId(t as u32), i), span);
            }
        }
    }
    for (t, info) in a.typed.types.iter().enumerate() {
        if let TypeKind::Enum(e) = &info.kind {
            for (vi, v) in e.variants.iter().enumerate() {
                if v.span == span {
                    return member(a, MemberRef::Variant(DefId(t as u32), vi), span);
                }
                if let Some(f) = v.fields.iter().find(|f| f.span == span) {
                    return found(binding(&f.name, &f.ty), Some(f.span));
                }
            }
        }
    }
    if let Some(kw) = kwargs.iter().find(|k| k.name == span) {
        let f = match res.uses.get(&kw.func) {
            Some(&Res::Func(f)) => Some(f),
            _ => match a.typed.member_refs.get(&kw.func) {
                Some(&MemberRef::Func(f)) => Some(f),
                _ => None,
            },
        };
        if let Some(sig) = f.and_then(|f| a.typed.sigs[f.0 as usize].as_ref()) {
            let map = instance_map(a, kw.func, &sig.tparams);
            if let Some(p) = sig.params.iter().find(|p| p.name == kw.text) {
                return found(binding(&p.name, &p.ty.subst(&map)), p.span);
            }
        }
        // A payload field of a case (`radius=` in `Shape.Circle(radius=2)`
        // or in `case Circle(radius=r)`), or a field of a record pattern.
        let variant = match res.uses.get(&kw.func) {
            Some(&Res::Ctor(t, i)) => Some((t, i)),
            _ => match a.typed.member_refs.get(&kw.func) {
                Some(&MemberRef::Variant(t, i)) => Some((t, i)),
                _ => None,
            },
        };
        if let Some((t, i)) = variant {
            let field = a
                .typed
                .enum_info(t)
                .and_then(|e| e.variants.get(i))
                .and_then(|v| v.fields.iter().find(|f| f.name == kw.text));
            if let Some(f) = field {
                let map = instance_map_for_type(a, kw.func, t);
                return found(binding(&f.name, &f.ty.subst(&map)), Some(f.span));
            }
        }
        if let Some(&t) = a.typed.type_refs.get(&kw.func) {
            let field = a
                .typed
                .record(t)
                .and_then(|r| r.fields.iter().find(|f| f.name == kw.text));
            if let Some(f) = field {
                return found(binding(&f.name, &f.ty), Some(f.span));
            }
        }
    }
    found(None, None)
}

/// A hook defined in a `module` or `posting`: it goes to the hook declared
/// in the contract, and hovers as the contract's signature with the
/// contract's type parameters replaced by the implementation's arguments.
fn hook_of_contract(a: &Analysis, span: Span) -> Option<Found> {
    for info in a.typed.types.iter() {
        let TypeKind::Impl(imp) = &info.kind else {
            continue;
        };
        let Some((hook, _)) = imp
            .funcs
            .iter()
            .find(|(_, f)| a.typed.res.func_decl(&a.module, *f).name.span == span)
        else {
            continue;
        };
        let contract = imp.contract?;
        let cinfo = &a.typed.types[contract.0 as usize];
        let TypeKind::Contract(c) = &cinfo.kind else {
            return None;
        };
        let h = c.hooks.iter().find(|h| &h.name == hook)?;
        let sig = a.typed.sigs[h.func.0 as usize].as_ref()?;
        let map = cinfo.instance(&imp.args);
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, p.ty.subst(&map)))
            .collect();
        let decl = a.typed.res.func_decl(&a.module, h.func);
        return Some(Found {
            span,
            hover: Some(format!(
                "def {}({}) -> {}{}",
                hook,
                params.join(", "),
                sig.ret.subst(&map),
                raises_text(a, &sig.raises)
            )),
            definition: Some(decl.name.span),
        });
    }
    None
}

fn func(a: &Analysis, f: FuncId, span: Span) -> Found {
    Found {
        span,
        hover: signature(a, f, Some(span)),
        definition: Some(a.typed.res.func_decl(&a.module, f).name.span),
    }
}

/// A field (`total: int`) or a method or property (its signature).
fn member(a: &Analysis, m: MemberRef, span: Span) -> Found {
    match m {
        MemberRef::Field(t, i) => {
            let Some(field) = a.typed.record(t).and_then(|r| r.fields.get(i)) else {
                return Found {
                    span,
                    hover: None,
                    definition: None,
                };
            };
            Found {
                span,
                hover: binding(&field.name, &field.ty),
                definition: Some(field.span),
            }
        }
        MemberRef::Func(f) => func(a, f, span),
        MemberRef::Variant(t, i) => {
            let Some(v) = a.typed.enum_info(t).and_then(|e| e.variants.get(i)) else {
                return Found {
                    span,
                    hover: None,
                    definition: None,
                };
            };
            let enum_name = &a.typed.types[t.0 as usize].name;
            let map = instance_map_for_type(a, span, t);
            let hover = if v.fields.is_empty() {
                format!("{enum_name}.{}", v.name)
            } else {
                let fields: Vec<String> = v
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, f.ty.subst(&map)))
                    .collect();
                format!("{enum_name}.{}({})", v.name, fields.join(", "))
            };
            Found {
                span,
                hover: Some(hover),
                definition: Some(v.span),
            }
        }
    }
}

/// A type's declaration header: `record Invoice implements Eq`,
/// `record InvoiceId(str)`, `type Cents = int`.
fn type_decl(a: &Analysis, t: DefId, span: Span) -> Found {
    let info = &a.typed.types[t.0 as usize];
    let decl = a.typed.res.type_decl(&a.module, t);
    let name = &info.name;
    let generics = if info.params.is_empty() {
        String::new()
    } else {
        let ps: Vec<&str> = info.params.iter().map(|p| p.name.as_str()).collect();
        format!("[{}]", ps.join(", "))
    };
    let name = &format!("{name}{generics}");
    let hover = match &info.kind {
        TypeKind::Record(r) => {
            let base = match &r.base {
                Some(base) => format!("({base})"),
                None => String::new(),
            };
            let known = r.base.as_ref().is_none_or(|b| !b.is_error());
            known.then(|| match &decl.relation {
                Some(rel) => format!("record {name}{base} implements {}", type_text(&rel.target)),
                None => format!("record {name}{base}"),
            })
        }
        TypeKind::Enum(_) => Some(match &decl.relation {
            Some(rel) => format!("enum {name} implements {}", type_text(&rel.target)),
            None => format!("enum {name}"),
        }),
        TypeKind::Alias { target } => {
            (!target.is_error()).then(|| format!("type {name} = {target}"))
        }
        TypeKind::Contract(_) => Some(format!("contract {name}")),
        TypeKind::Impl(i) => i.contract.map(|c| {
            let ty = Type::Named(
                c,
                a.typed.types[c.0 as usize].name.as_str().into(),
                i.args.clone(),
            );
            let word = if decl.head == DeclHead::Posting {
                "posting"
            } else {
                "module"
            };
            format!("{word} {name} implements {ty}")
        }),
    };
    Found {
        span,
        hover,
        definition: Some(info.span),
    }
}

/// A type annotation as written (without its layout).
fn type_text(t: &TypeExpr) -> String {
    match &t.kind {
        TypeExprKind::Name { name, args } if args.is_empty() => name.name.clone(),
        TypeExprKind::Name { name, args } => {
            let args: Vec<String> = args.iter().map(type_text).collect();
            format!("{}[{}]", name.name, args.join(", "))
        }
        TypeExprKind::None => "None".into(),
        TypeExprKind::Union(parts) => parts.iter().map(type_text).collect::<Vec<_>>().join(" | "),
        TypeExprKind::Fn {
            params,
            ret,
            raises,
        } => {
            let params: Vec<String> = params.iter().map(type_text).collect();
            let mut out = format!("fn({}) -> {}", params.join(", "), type_text(ret));
            if let Some(r) = raises {
                let types: Vec<String> = r.types.iter().map(type_text).collect();
                out += &format!(" raises {}", types.join(" | "));
            }
            out
        }
        TypeExprKind::Paren(inner) => format!("({})", type_text(inner)),
        TypeExprKind::Error => "...".into(),
    }
}

/// `name: T`, or nothing when the type is unknown.
fn binding(name: &str, ty: &Type) -> Option<String> {
    (!ty.is_error()).then(|| format!("{name}: {ty}"))
}

/// `def f(a: int, b: str) -> bool`, `property total(self) -> int`, or
/// nothing when the header had a syntax error.
///
/// A generic function shows its type parameters at its declaration
/// (`def first[T: Eq](xs: list[T]) -> T`), and the instantiated signature at
/// a call that was instantiated (`def first(xs: list[int]) -> int`).
/// ` raises A | B`, or nothing.
fn raises_text(a: &Analysis, raises: &[Type]) -> String {
    if raises.is_empty() {
        return String::new();
    }
    format!(" raises {}", error_names(a, raises))
}

fn signature(a: &Analysis, f: FuncId, at: Option<Span>) -> Option<String> {
    let sig = a.typed.sigs[f.0 as usize].as_ref()?;
    let method = !a.typed.res.is_top_level(f);
    let map = at.map_or_else(Vec::new, |s| instance_map(a, s, &sig.tparams));
    let generics = if map.is_empty() && !sig.tparams.is_empty() {
        let ps: Vec<String> = sig
            .tparams
            .iter()
            .map(|p| {
                if p.eq {
                    format!("{}: Eq", p.name)
                } else {
                    p.name.clone()
                }
            })
            .collect();
        format!("[{}]", ps.join(", "))
    } else {
        String::new()
    };
    let params = sig
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if method && i == 0 {
                p.name.clone()
            } else {
                format!("{}: {}", p.name, p.ty.subst(&map))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let decl = a.typed.res.func_decl(&a.module, f);
    let head = decl.head.as_str();
    let name = &decl.name.name;
    Some(format!(
        "{head} {name}{generics}({params}) -> {}{}",
        sig.ret.subst(&map),
        raises_text(a, &sig.raises)
    ))
}

/// The type arguments of the generic call or construction whose callee name
/// is at `name`: the innermost instantiated call around it.
fn instance_args(a: &Analysis, name: Span) -> Option<&Vec<Type>> {
    a.typed
        .instances
        .iter()
        .filter(|(s, _)| s.start <= name.start && name.end <= s.end)
        .min_by_key(|(s, _)| s.end - s.start)
        .map(|(_, t)| t)
}

fn instance_map(
    a: &Analysis,
    name: Span,
    tparams: &[crate::sema::check::TypeParamInfo],
) -> Vec<(crate::sema::types::TypeParamId, Type)> {
    if tparams.is_empty() {
        return Vec::new();
    }
    let Some(args) = instance_args(a, name) else {
        return Vec::new();
    };
    tparams
        .iter()
        .zip(args)
        .map(|(p, t)| (p.id, t.clone()))
        .collect()
}

/// The same for a generic enum `t` constructed at `name`.
fn instance_map_for_type(
    a: &Analysis,
    name: Span,
    t: DefId,
) -> Vec<(crate::sema::types::TypeParamId, Type)> {
    instance_map(a, name, &a.typed.types[t.0 as usize].params)
}

/// A keyword argument: its name, and the span of the called function's
/// name (`f` in `f(x=1)`, `m` in `inv.m(x=1)`).
struct KwArg {
    name: Span,
    text: String,
    func: Span,
}

fn keyword_args(module: &Module) -> Vec<KwArg> {
    let mut out = Vec::new();
    for decl in all_decls(module) {
        if let Some(body) = &decl.body {
            block(body, &mut out);
        }
    }
    out
}

fn block(b: &Block, out: &mut Vec<KwArg>) {
    for stmt in &b.stmts {
        match &stmt.kind {
            StmtKind::Let { value, except, .. } => {
                expr(value, out);
                if let Some(ex) = except {
                    block(&ex.block, out);
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Raise(Some(e)) | StmtKind::Expr(e) => {
                expr(e, out)
            }
            StmtKind::Try { body, arms, .. } => {
                block(body, out);
                for arm in arms {
                    if let Some(p) = &arm.pattern {
                        pattern(p, out);
                    }
                    if let Some(g) = &arm.guard {
                        expr(g, out);
                    }
                    block(&arm.body, out);
                }
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                for br in branches {
                    expr(&br.cond, out);
                    block(&br.body, out);
                }
                if let Some(b) = else_body {
                    block(b, out);
                }
            }
            StmtKind::Match { scrutinee, arms } => {
                expr(scrutinee, out);
                for arm in arms {
                    pattern(&arm.pattern, out);
                    if let Some(g) = &arm.guard {
                        expr(g, out);
                    }
                    block(&arm.body, out);
                }
            }
            StmtKind::Return(None) | StmtKind::Raise(None) | StmtKind::Pass | StmtKind::Error => {}
        }
    }
}

/// The `field=` names in constructor patterns.
fn pattern(p: &Pattern, out: &mut Vec<KwArg>) {
    match &p.kind {
        PatternKind::Ctor {
            name,
            args: Some(args),
            ..
        } => {
            for a in args {
                if let Some(n) = &a.name {
                    out.push(KwArg {
                        name: n.span,
                        text: n.name.clone(),
                        func: name.span,
                    });
                }
                pattern(&a.pat, out);
            }
        }
        PatternKind::Or(ps) | PatternKind::Tuple(ps) => ps.iter().for_each(|x| pattern(x, out)),
        PatternKind::List { items, .. } => items.iter().for_each(|x| pattern(x, out)),
        PatternKind::As { pat, .. } | PatternKind::Paren(pat) => pattern(pat, out),
        _ => {}
    }
}

fn expr(e: &Expr, out: &mut Vec<KwArg>) {
    match &e.kind {
        ExprKind::Call { func, args } => {
            expr(func, out);
            for a in args {
                if let Some(kw) = &a.name {
                    let func = match &func.kind {
                        ExprKind::Field { name, .. } => name.span,
                        _ => func.span,
                    };
                    out.push(KwArg {
                        name: kw.span,
                        text: kw.name.clone(),
                        func,
                    });
                }
                expr(&a.value, out);
            }
        }
        ExprKind::Field { base, .. } => expr(base, out),
        ExprKind::Index { base, index } => {
            expr(base, out);
            expr(index, out);
        }
        ExprKind::Paren(inner) | ExprKind::Unary { operand: inner, .. } => expr(inner, out),
        ExprKind::Binary { lhs, rhs, .. } => {
            expr(lhs, out);
            expr(rhs, out);
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => {
            expr(then, out);
            expr(cond, out);
            expr(otherwise, out);
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(e, _) = p {
                    expr(e, out);
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => {
            for e in items {
                expr(e, out);
            }
        }
        ExprKind::Lambda(l) => expr(&l.body, out),
        ExprKind::Comprehension { elem, clauses } => {
            for c in clauses {
                match c {
                    CompClause::For { iter: e, .. } | CompClause::If { cond: e, .. } => {
                        expr(e, out)
                    }
                }
            }
            expr(elem, out);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Name(_)
        | ExprKind::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::SourceMap;

    fn analysis(src: &str) -> Analysis {
        let mut map = SourceMap::new();
        let f = map.add("t.ouro", src);
        crate::analyze(&map, f)
    }

    /// Hover text at the `n`th occurrence (0-based) of `needle`, with the
    /// cursor `off` bytes into it.
    fn hover_at(src: &str, needle: &str, n: usize, off: usize) -> Option<String> {
        let a = analysis(src);
        let pos = src.match_indices(needle).nth(n).unwrap().0 + off;
        at(&a, FileId(0), pos).and_then(|f| f.hover)
    }

    /// The text of the line the definition of the `n`th `needle` is on, and
    /// the definition's own text.
    fn def_at(src: &str, needle: &str, n: usize) -> Option<(usize, String)> {
        let a = analysis(src);
        let pos = src.match_indices(needle).nth(n).unwrap().0;
        let d = at(&a, FileId(0), pos)?.definition?;
        Some((d.start, src[d.start..d.end].to_string()))
    }

    const SRC: &str = "\
def lookup(key: str, fallback: int | None) -> int | None:
    found: int | None = fallback
    if found is not None:
        return found + 1
    return found

def main() -> None:
    result = lookup(\"a\", fallback=3)
    print(f\"{result}\")
    print(1)
";

    #[test]
    fn hover_shows_types_in_ouro_syntax() {
        // A parameter at its binding and at a use.
        assert_eq!(
            hover_at(SRC, "fallback", 0, 0).as_deref(),
            Some("fallback: int | None")
        );
        assert_eq!(
            hover_at(SRC, "fallback", 1, 3).as_deref(),
            Some("fallback: int | None")
        );
        // A local at its binding; cursor just past the end still counts.
        assert_eq!(
            hover_at(SRC, "found", 0, 5).as_deref(),
            Some("found: int | None")
        );
        // A narrowed use shows the narrowed type; outside the branch, not.
        assert_eq!(hover_at(SRC, "found", 2, 0).as_deref(), Some("found: int"));
        assert_eq!(
            hover_at(SRC, "found", 3, 0).as_deref(),
            Some("found: int | None")
        );
        // A function, at its definition and at a call.
        let sig = "def lookup(key: str, fallback: int | None) -> int | None";
        assert_eq!(hover_at(SRC, "lookup", 0, 1).as_deref(), Some(sig));
        assert_eq!(hover_at(SRC, "lookup", 1, 0).as_deref(), Some(sig));
        // A keyword argument shows its parameter.
        assert_eq!(
            hover_at(SRC, "fallback=", 0, 0).as_deref(),
            Some("fallback: int | None")
        );
        // An inferred local, used inside an f-string.
        assert_eq!(
            hover_at(SRC, "result", 1, 0).as_deref(),
            Some("result: int | None")
        );
    }

    #[test]
    fn hover_on_nothing_interesting_is_empty() {
        let a = analysis(SRC);
        // A literal, a keyword, whitespace.
        for (needle, off) in [("(1)", 1), ("return", 0), ("    print(1)", 1)] {
            let pos = SRC.find(needle).unwrap() + off;
            assert_eq!(
                at(&a, FileId(0), pos).and_then(|f| f.hover),
                None,
                "{needle}"
            );
        }
        // A built-in: its signature, but nowhere to go.
        let f = at(&a, FileId(0), SRC.find("print").unwrap()).unwrap();
        assert!(f.hover.unwrap().starts_with("print(x, ...) -> None"));
        assert_eq!(f.definition, None);
    }

    #[test]
    fn definition_jumps_to_bindings_and_declarations() {
        let param = SRC.find("fallback").unwrap();
        assert_eq!(def_at(SRC, "fallback", 1), Some((param, "fallback".into())));
        let local = SRC.find("found").unwrap();
        assert_eq!(def_at(SRC, "found", 2), Some((local, "found".into())));
        let func = SRC.find("lookup").unwrap();
        assert_eq!(def_at(SRC, "lookup", 1), Some((func, "lookup".into())));
        // A keyword argument goes to the parameter.
        assert_eq!(
            def_at(SRC, "fallback=", 0),
            Some((param, "fallback".into()))
        );
        let result = SRC.find("result").unwrap();
        assert_eq!(def_at(SRC, "result", 1), Some((result, "result".into())));
    }

    #[test]
    fn hover_on_comprehension_names_shows_their_element_types() {
        let src = "\
def f(words: list[str], counts: list[int | None]) -> list[tuple[str, int]]:
    return [(w, c) for w in words for c in counts if c is not None]
";
        // At the binding: the element type of the list it goes through.
        assert_eq!(hover_at(src, "w in", 0, 0).as_deref(), Some("w: str"));
        assert_eq!(
            hover_at(src, "c in", 0, 0).as_deref(),
            Some("c: int | None")
        );
        // At a use: narrowed by the `if` clause before it.
        assert_eq!(hover_at(src, "(w, c)", 0, 4).as_deref(), Some("c: int"));
        assert_eq!(
            hover_at(src, "c is", 0, 0).as_deref(),
            Some("c: int | None")
        );
        // Go-to-definition goes to the `for`.
        let bound = src.find("c in").unwrap();
        let a = analysis(src);
        let use_pos = src.find("(w, c)").unwrap() + 4;
        assert_eq!(
            at(&a, FileId(0), use_pos)
                .unwrap()
                .definition
                .unwrap()
                .start,
            bound
        );
        // The parameter's type, in Ouro syntax.
        assert_eq!(
            hover_at(src, "f(", 0, 0).as_deref(),
            Some("def f(words: list[str], counts: list[int | None]) -> list[tuple[str, int]]")
        );
    }

    #[test]
    fn locals_in_sibling_branches_go_to_their_own_binding() {
        let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
        return y
    else:
        y = 2
        return y
";
        let first = src.find("y = 1").unwrap();
        let second = src.find("y = 2").unwrap();
        let pos = |n| src.match_indices("return y").nth(n).unwrap().0 + 7;
        let a = analysis(src);
        assert_eq!(
            at(&a, FileId(0), pos(0)).unwrap().definition.unwrap().start,
            first
        );
        assert_eq!(
            at(&a, FileId(0), pos(1)).unwrap().definition.unwrap().start,
            second
        );
    }

    #[test]
    fn works_with_a_syntax_error_in_another_function() {
        let src = "\
def broken(x: int) -> int:
    return x +

def scale(amount: int, factor: int) -> int:
    total = amount * factor
    return total

def main() -> None:
    print(scale(2, factor=3))
";
        let a = analysis(src);
        assert!(a.diagnostics.iter().any(|d| d.is_error()));
        assert_eq!(
            hover_at(src, "amount", 1, 0).as_deref(),
            Some("amount: int")
        );
        assert_eq!(hover_at(src, "total", 1, 0).as_deref(), Some("total: int"));
        assert_eq!(
            hover_at(src, "scale", 1, 0).as_deref(),
            Some("def scale(amount: int, factor: int) -> int")
        );
        let total = src.find("total").unwrap();
        assert_eq!(def_at(src, "total", 1), Some((total, "total".into())));
        let factor = src.find("factor").unwrap();
        assert_eq!(def_at(src, "factor=", 0), Some((factor, "factor".into())));
        let scale = src.find("scale").unwrap();
        assert_eq!(def_at(src, "scale", 1), Some((scale, "scale".into())));
        // The broken function's parameter is still known at its binding.
        assert_eq!(hover_at(src, "x: int", 0, 0).as_deref(), Some("x: int"));
    }

    const RECORDS: &str = "\
record InvoiceId(str)
type Cents = int

record Invoice implements Eq:
    id: InvoiceId
    total: Cents
    note: str | None = None

    property doubled(self) -> int:
        return self.total * 2

    def with_total(self, total: int) -> Invoice:
        return replace(self, total=total)

def main() -> None:
    inv = Invoice(id=InvoiceId(\"a\"), total=3)
    print(inv.total, inv.doubled, inv.with_total(total=4).id.value)
";

    #[test]
    fn hover_on_records_fields_and_types() {
        let h = |needle, n, off| hover_at(RECORDS, needle, n, off);
        // A field access shows the field's type (aliases expanded).
        assert_eq!(h("inv.total", 0, 4).as_deref(), Some("total: int"));
        assert_eq!(h("self.total", 0, 5).as_deref(), Some("total: int"));
        // A field at its declaration, and a constructor keyword.
        assert_eq!(h("note: str", 0, 0).as_deref(), Some("note: str | None"));
        assert_eq!(h("total=3", 0, 0).as_deref(), Some("total: int"));
        // A property and a method.
        assert_eq!(
            h("inv.doubled", 0, 4).as_deref(),
            Some("property doubled(self) -> int")
        );
        assert_eq!(
            h("with_total(total", 0, 0).as_deref(),
            Some("def with_total(self, total: int) -> Invoice")
        );
        // A method's keyword argument shows its parameter.
        assert_eq!(h("total=4", 0, 0).as_deref(), Some("total: int"));
        // Type names show their declaration header, wherever they appear.
        let header = Some("record Invoice implements Eq");
        assert_eq!(h("Invoice implements", 0, 0).as_deref(), header);
        assert_eq!(h("-> Invoice:", 0, 3).as_deref(), header);
        assert_eq!(h("Invoice(id", 0, 0).as_deref(), header);
        assert_eq!(
            h("InvoiceId", 1, 0).as_deref(),
            Some("record InvoiceId(str)")
        );
        assert_eq!(h("Cents", 1, 0).as_deref(), Some("type Cents = int"));
        assert_eq!(h("id.value", 0, 3).as_deref(), None);
    }

    #[test]
    fn definition_from_fields_and_type_names() {
        let decl = |needle: &str| {
            let at = RECORDS.find(needle).unwrap();
            let word: String = needle
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            Some((at, word))
        };
        // Field use, constructor keyword, `replace` keyword -> the field.
        let field = |needle: &str, n: usize, off: usize| {
            let a = analysis(RECORDS);
            let pos = RECORDS.match_indices(needle).nth(n).unwrap().0 + off;
            at(&a, FileId(0), pos)
                .and_then(|f| f.definition)
                .map(|d| (d.start, RECORDS[d.start..d.end].to_string()))
        };
        assert_eq!(field("inv.total", 0, 4), decl("total: Cents"));
        assert_eq!(field("total=3", 0, 0), decl("total: Cents"));
        assert_eq!(field("total=total", 0, 0), decl("total: Cents"));
        assert_eq!(field("self.total", 0, 5), decl("total: Cents"));
        assert_eq!(field("id=", 0, 0), decl("id: InvoiceId"));
        // Methods and properties -> their declaration.
        assert_eq!(field("inv.doubled", 0, 4), decl("doubled(self)"));
        assert_eq!(field("with_total(total=4", 0, 0), decl("with_total(self"));
        // Type names -> the record or alias.
        assert_eq!(field("Invoice(id", 0, 0), decl("Invoice implements"));
        assert_eq!(field("-> Invoice", 0, 3), decl("Invoice implements"));
        assert_eq!(field("InvoiceId", 1, 0), decl("InvoiceId(str)"));
        assert_eq!(field("InvoiceId(", 0, 0), decl("InvoiceId(str)"));
        assert_eq!(field("Cents", 1, 0), decl("Cents = int"));
    }

    const ENUMS: &str = "\
enum Shape:
    Circle(radius: int)
    Rect(width: int, height: int)
    Empty

record Point:
    x: int
    y: int

def identity[T](x: T) -> T:
    return x

def has[T: Eq](xs: list[T], x: T) -> bool:
    return False

def area(s: Shape) -> int:
    match s:
        case Circle(radius=r):
            return 3 * r * r
        case Rect(w, h) if w > h:
            return w * h
        case Empty:
            return 0
        case _:
            return 1

record ParseError:
    message: str

def parse(n: int) -> int raises ParseError:
    if n < 0:
        raise ParseError(message=\"negative\")
    return n

def use(p: Point) -> int:
    match p:
        case Point(x=0, y=y):
            return y
        case Point():
            return 0

def main() -> None:
    c = Shape.Circle(radius=2)
    e = Shape.Empty
    n = identity(5)
    b = has([1, 2], 3)
    v = parse(1) except err:
        return
    print(area(c), area(e), n, b, v)
";

    #[test]
    fn hover_on_enum_cases_patterns_and_generics() {
        let h = |needle, n, off| hover_at(ENUMS, needle, n, off);
        // The enum and its cases.
        assert_eq!(h("enum Shape", 0, 5).as_deref(), Some("enum Shape"));
        assert_eq!(
            h("Circle(radius: int)", 0, 0).as_deref(),
            Some("Shape.Circle(radius: int)")
        );
        assert_eq!(
            h("Shape.Circle(radius=2)", 0, 6).as_deref(),
            Some("Shape.Circle(radius: int)")
        );
        assert_eq!(h("Shape.Empty", 0, 6).as_deref(), Some("Shape.Empty"));
        // Cases and bindings in patterns.
        assert_eq!(
            h("case Circle(", 0, 5).as_deref(),
            Some("Shape.Circle(radius: int)")
        );
        assert_eq!(h("radius=r", 0, 0).as_deref(), Some("radius: int"));
        assert_eq!(h("radius=r", 0, 7).as_deref(), Some("r: int"));
        assert_eq!(h("case Rect(w, h)", 0, 10).as_deref(), Some("w: int"));
        assert_eq!(h("w > h", 0, 0).as_deref(), Some("w: int"));
        assert_eq!(h("case Empty", 0, 5).as_deref(), Some("Shape.Empty"));
        // Record patterns: the record and its fields.
        assert_eq!(h("Point(x=0", 0, 0).as_deref(), Some("record Point"));
        assert_eq!(h("x=0", 0, 0).as_deref(), Some("x: int"));
        assert_eq!(h("y=y", 0, 2).as_deref(), Some("y: int"));
        // Keyword arguments of a case constructor.
        assert_eq!(h("radius=2", 0, 0).as_deref(), Some("radius: int"));
        // Error types in `raises` and in `raise`; signatures show `raises`.
        assert_eq!(
            h("raises ParseError", 0, 8).as_deref(),
            Some("record ParseError")
        );
        assert_eq!(
            h("raise ParseError(", 0, 6).as_deref(),
            Some("record ParseError")
        );
        assert_eq!(
            h("parse(n: int)", 0, 0).as_deref(),
            Some("def parse(n: int) -> int raises ParseError")
        );
        // `except` bindings.
        assert_eq!(h("except err", 0, 7).as_deref(), Some("err: ParseError"));
        assert_eq!(h("v = parse", 0, 0).as_deref(), Some("v: int"));
        // Generic signatures: declared, and instantiated at each call.
        assert_eq!(
            h("identity[T]", 0, 0).as_deref(),
            Some("def identity[T](x: T) -> T")
        );
        assert_eq!(
            h("has[T: Eq]", 0, 0).as_deref(),
            Some("def has[T: Eq](xs: list[T], x: T) -> bool")
        );
        assert_eq!(
            h("identity(5)", 0, 0).as_deref(),
            Some("def identity(x: int) -> int")
        );
        assert_eq!(
            h("has([1, 2]", 0, 0).as_deref(),
            Some("def has(xs: list[int], x: int) -> bool")
        );
        assert_eq!(h("n = identity", 0, 0).as_deref(), Some("n: int"));
    }

    #[test]
    fn definition_from_enum_cases_and_patterns() {
        let def = |needle: &str, n: usize, off: usize| {
            let a = analysis(ENUMS);
            let pos = ENUMS.match_indices(needle).nth(n).unwrap().0 + off;
            at(&a, FileId(0), pos)
                .and_then(|f| f.definition)
                .map(|d| (d.start, ENUMS[d.start..d.end].to_string()))
        };
        let decl = |needle: &str, n: usize| {
            let at = ENUMS.match_indices(needle).nth(n).unwrap().0;
            let word: String = needle
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            Some((at, word))
        };
        // A construction, a unit case and a pattern all go to the case.
        assert_eq!(def("Shape.Circle(", 0, 6), decl("Circle(radius: int)", 0));
        assert_eq!(def("Shape.Empty", 0, 6), decl("Empty\n\nrecord", 0));
        assert_eq!(def("case Circle(", 0, 5), decl("Circle(radius: int)", 0));
        assert_eq!(def("case Rect(w", 0, 5), decl("Rect(width", 0));
        assert_eq!(def("case Empty", 0, 5), decl("Empty\n\nrecord", 0));
        // A field name in a pattern or a construction goes to the field.
        assert_eq!(def("radius=r", 0, 0), decl("radius: int", 0));
        assert_eq!(def("radius=2", 0, 0), decl("radius: int", 0));
        // A binding goes to the pattern that binds it.
        assert_eq!(def("r * r", 0, 0), decl("r)", 0));
        assert_eq!(def("w * h", 0, 0), decl("w, h", 0));
        // A record pattern's name and fields.
        assert_eq!(def("Point(x=0", 0, 0), decl("Point:", 0));
        assert_eq!(def("x=0", 0, 0), decl("x: int", 0));
        // A generic function's name from its call.
        assert_eq!(def("identity(5)", 0, 0), decl("identity[T]", 0));
        // An error type in `raises` goes to its declaration.
        assert_eq!(def("raises ParseError", 0, 8), decl("ParseError:", 0));
    }

    const CONTRACT_SRC: &str = "\
contract Greeter[T]:
    id: str

    def name(subject: T) -> str


record Person:
    first: str


module Friendly implements Greeter[Person]:
    id = \"friendly\"

    def name(subject: Person) -> str:
        return subject.first


def main() -> None:
    print(Friendly.name(Person(first=\"Ada\")))
";

    #[test]
    fn hook_hover_and_definition_use_the_contract() {
        let hover = hover_at(CONTRACT_SRC, "name(subject: Person)", 0, 1).unwrap();
        assert_eq!(hover, "def name(subject: Person) -> str");
        let (_, text) = def_at(CONTRACT_SRC, "name(subject: Person)", 0).unwrap();
        assert_eq!(text, "name");
        let (start, _) = def_at(CONTRACT_SRC, "name(subject: Person)", 0).unwrap();
        assert_eq!(start, CONTRACT_SRC.find("name(subject: T)").unwrap());
    }

    const TRY_SRC: &str = "\
record Oops:
    message: str

enum Bad:
    NotFound(id: int)
    Gone

def boom(n: int) -> int raises Bad | Oops:
    if n > 0:
        raise Bad.NotFound(n)
    raise Oops(message=\"x\")

def run(n: int) -> str:
    try:
        return str(boom(n))
    except NotFound(id=found):
        return str(found)
    except Oops as problem:
        return problem.message
    except Gone:
        return \"gone\"
";

    #[test]
    fn hover_and_definition_in_try_except() {
        let h = |needle, n, off| hover_at(TRY_SRC, needle, n, off);
        // Bindings in `except` patterns have the error's types.
        assert_eq!(h("id=found", 0, 3).as_deref(), Some("found: int"));
        assert_eq!(h("as problem", 0, 3).as_deref(), Some("problem: Oops"));
        assert_eq!(h("problem.message", 0, 0).as_deref(), Some("problem: Oops"));
        // The case and the type are named in the pattern.
        assert_eq!(
            h("except NotFound", 0, 7).as_deref(),
            Some("Bad.NotFound(id: int)")
        );
        assert_eq!(h("except Oops", 0, 7).as_deref(), Some("record Oops"));
        // The signature of a function that raises.
        assert_eq!(
            h("boom(n: int)", 0, 0).as_deref(),
            Some("def boom(n: int) -> int raises Bad | Oops")
        );
        // A use of a binding goes to the pattern that binds it.
        let (at_def, text) = def_at(TRY_SRC, "found)", 0).unwrap();
        assert_eq!(text, "found");
        assert_eq!(at_def, TRY_SRC.find("found").unwrap());
        let (_, text) = def_at(TRY_SRC, "problem.message", 0).unwrap();
        assert_eq!(text, "problem");
        // The error type in `raises` goes to its declaration.
        let (at_def, text) = def_at(TRY_SRC, "Bad | Oops", 0).unwrap();
        assert_eq!(text, "Bad");
        assert_eq!(at_def, TRY_SRC.find("Bad:").unwrap());
    }
}
