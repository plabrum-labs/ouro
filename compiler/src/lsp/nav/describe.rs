//! What a name is: its hover text and where it is bound.

use super::hover::*;
use super::kwargs::*;
use super::*;

pub(super) fn describe(a: &Analysis, span: Span, kwargs: &[KwArg]) -> Found {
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
            Imported::Builtin(b) => found(Some(crate::lsp::builtins::builtin_hover(b)), None),
            Imported::Checked => found(
                Some(
                    "contract Checked (from checks)\n\ndef check(self) -> None raises Invalid\n\nConstructors and `replace` run `check`. A build from constants is checked while compiling; any other build can raise `Invalid`."
                        .to_string(),
                ),
                None,
            ),
            Imported::Module(name, file) => {
                found(Some(format!("module {name}")), Some(Span::point(file, 0)))
            }
        };
    }
    if let Some(f) = crate::constructs::orm::lsp::describe(a, span) {
        return f;
    }
    if let Some(f) = crate::constructs::rust::lsp::describe(a, span) {
        return f;
    }
    if let Some(f) = crate::constructs::deps::lsp::describe(a, span) {
        return f;
    }
    if let Some(f) = crate::constructs::web::lsp::describe(a, span) {
        return f;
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
            Res::Builtin(b) => found(Some(crate::lsp::builtins::builtin_hover(b)), None),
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
    if let Some(&crate::pipeline::sema::typed::Access::Descriptor(imp)) =
        a.typed.accesses.get(&span)
    {
        let info = &a.typed.types[imp.0 as usize];
        return found(
            Some(format!("posting {}: its descriptor", info.name)),
            Some(info.span),
        );
    }
    for (s, acc) in a.typed.accesses.iter() {
        if let Some((fs, name)) = date_field(*s, acc) {
            if fs == span {
                return found(crate::lsp::builtins::date_field_hover(name), None);
            }
        }
    }
    if let Some(f) = crate::constructs::strings::lsp::call_hover(a, span) {
        return f;
    }
    if let Some(f) = crate::constructs::dicts::lsp::call_hover(a, span) {
        return f;
    }
    if let Some(f) = hook_of_contract(a, span) {
        return f;
    }
    if let Some(&m) = a.typed.member_refs.get(&span) {
        let found = member(a, m, span);
        if let MemberRef::Field(t, i) = m {
            if let (Some(field), Some(ty)) = (
                a.typed.record(t).and_then(|r| r.fields.get(i)),
                field_ref_type(a, span).or_else(|| narrowed_field(a, span)),
            ) {
                return Found {
                    hover: binding(&field.name, &ty),
                    ..found
                };
            }
        }
        return found;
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
pub(super) fn hook_of_contract(a: &Analysis, span: Span) -> Option<Found> {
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

pub(super) fn func(a: &Analysis, f: FuncId, span: Span) -> Found {
    Found {
        span,
        hover: crate::constructs::deps::lsp::hover(a, f)
            .or_else(|| crate::constructs::guards::lsp::hover(a, f, signature(a, f, Some(span)))),
        definition: Some(a.typed.res.func_decl(&a.module, f).name.span),
    }
}

/// Appends a docstring to the hover as prose below the code.
fn with_doc(hover: Option<String>, doc: Option<&DocString>) -> Option<String> {
    let hover = hover?;
    match doc.map(|d| clean_doc(&d.text)) {
        Some(text) if !text.is_empty() => Some(format!("{hover}\n\n{text}")),
        _ => Some(hover),
    }
}

/// Like Python's `inspect.cleandoc`: drops leading and trailing blank
/// lines and the indentation shared by the lines after the first.
fn clean_doc(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let indent = lines
        .iter()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut out: Vec<&str> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i == 0 {
                l.trim_start()
            } else {
                l.get(indent.min(l.len() - l.trim_start().len())..)
                    .unwrap_or("")
            }
        })
        .collect();
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let skip = out.iter().take_while(|l| l.trim().is_empty()).count();
    out[skip..].join("\n")
}

/// A field (`total: int`) or a method or property (its signature).
pub(super) fn member(a: &Analysis, m: MemberRef, span: Span) -> Found {
    match m {
        MemberRef::Field(t, i) => {
            let Some(field) = a.typed.record(t).and_then(|r| r.fields.get(i)) else {
                return Found {
                    span,
                    hover: None,
                    definition: None,
                };
            };
            let doc = a
                .typed
                .res
                .type_decl(&a.module, t)
                .members
                .iter()
                .find_map(|m| match m {
                    Member::Field(f) if f.name.name == field.name => f.doc.as_ref(),
                    _ => None,
                });
            Found {
                span,
                hover: with_doc(binding(&field.name, &field.ty), doc),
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
pub(super) fn type_decl(a: &Analysis, t: DefId, span: Span) -> Found {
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
            match &i.target {
                Some(target) => format!("{target} implements {ty}"),
                None => {
                    let word = if decl.head == DeclHead::Posting {
                        "posting"
                    } else {
                        "module"
                    };
                    format!("{word} {name} implements {ty}")
                }
            }
        }),
    };
    Found {
        span,
        hover: with_doc(hover, decl.doc.as_ref()),
        definition: Some(info.span),
    }
}

/// The type of `Record.field` (a `Field[Record, T]`) when `name` is its field.
fn field_ref_type(a: &Analysis, name: Span) -> Option<Type> {
    let (access, _) = a.typed.accesses.iter().find(|(s, acc)| {
        matches!(acc, crate::pipeline::sema::typed::Access::FieldRef(..))
            && s.file == name.file
            && s.end == name.end
    })?;
    a.typed.expr_types.get(access).cloned()
}

fn narrowed_field(a: &Analysis, name: Span) -> Option<Type> {
    let access = a
        .typed
        .unwraps
        .iter()
        .find(|s| s.file == name.file && s.end == name.end && s.start < name.start)?;
    a.typed.expr_types.get(access).cloned()
}
