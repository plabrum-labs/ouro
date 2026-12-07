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

use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::*;
use crate::pipeline::sema::info::TypeKind;
use crate::pipeline::sema::resolve::{FuncId, Item, Res};
use crate::pipeline::sema::typed::MemberRef;
use crate::pipeline::sema::types::{DefId, Type};
use crate::Analysis;

mod describe;
mod hover;
mod kwargs;

use describe::*;
use hover::*;
pub(crate) use kwargs::method_calls;
use kwargs::*;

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
            .filter(|d| d.span.file != crate::driver::source::PRELUDE_FILE)
    };
    own().chain(own().flat_map(|d| {
        d.members.iter().filter_map(|m| match m {
            Member::Decl(d) => Some(d),
            Member::Field(_) | Member::Const(_) => None,
        })
    }))
}

pub(crate) fn func_found(a: &Analysis, f: FuncId, span: Span) -> Found {
    describe::func(a, f, span)
}

/// The name at byte offset `pos`, if any. A cursor just past the end of a
/// name counts as on it, as editors place the cursor between characters.
pub fn at(a: &Analysis, file: FileId, pos: usize) -> Option<Found> {
    let mut names: Vec<Span> = Vec::new();
    let res = &a.typed.res;
    // Form names first: a member's declaration name spans its group part too.
    names.extend(crate::constructs::orm::lsp::names(a));
    names.extend(crate::constructs::deps::lsp::names(a));
    names.extend(crate::constructs::web::lsp::names(a));
    names.extend(crate::constructs::macros::lsp::names(a));
    names.extend(res.uses.keys());
    names.extend(res.bindings.keys());
    names.extend(all_decls(&a.module).map(|d| d.name.span));
    names.extend(
        a.module
            .decls
            .iter()
            .filter(|d| d.span.file != crate::driver::source::PRELUDE_FILE)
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
            if info.span.file == crate::driver::source::PRELUDE_FILE {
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
        matches!(acc, crate::pipeline::sema::typed::Access::Descriptor(_)).then_some(*s)
    }));
    names.extend(
        a.typed
            .accesses
            .iter()
            .filter_map(|(s, acc)| date_field(*s, acc).map(|f| f.0)),
    );
    let kwargs = keyword_args(&a.module);
    names.extend(crate::constructs::json::lsp::call_names(a));
    names.extend(crate::constructs::strings::lsp::call_names(a));
    names.extend(kwargs.iter().map(|k| k.name));
    let imported = import_names(a);
    names.extend(imported.iter().map(|(s, _)| *s));
    names.retain(|s| s.file == file);
    let span = names
        .iter()
        .find(|s| s.start <= pos && pos < s.end)
        .or_else(|| names.iter().find(|s| s.end == pos && !s.is_empty()))
        .copied()?;
    let mut found =
        crate::constructs::macros::lsp::at(a, span).unwrap_or_else(|| describe(a, span, &kwargs));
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

/// What an import line names.
enum Imported {
    /// A name of `from m import name`.
    Item(Item),
    /// A module path: its dotted name, and its file.
    Module(String, FileId),
    /// A name of a built-in module (`from math import exp`).
    Builtin(crate::pipeline::sema::resolve::Builtin),
    /// The built-in `Checked` contract (`from checks import Checked`).
    Checked,
    /// The built-in `Json` contract (`from json import Json`).
    Json,
}

/// Every name an `import` or `from ... import` line brings in, and every
/// module path on those lines, with what each refers to.
fn import_names(a: &Analysis) -> Vec<(Span, Imported)> {
    let res = &a.typed.res;
    let mut out = Vec::new();
    for (mi, m) in res.modules.iter().enumerate() {
        for li in &m.imports {
            let (ImportKind::Module(path) | ImportKind::From { path, .. }) = &li.import.kind;
            let Some(t) = li.target else {
                if let ImportKind::From { names, .. } = &li.import.kind {
                    for n in names {
                        if let Some(b) = crate::pipeline::sema::resolve::Builtin::in_module(
                            &path.dotted(),
                            &n.name,
                        ) {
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
                    } else if n.name == "Checked" && res.scopes[mi].checked.is_some() {
                        out.push((n.span, Imported::Checked));
                    } else if n.name == "Json" && res.scopes[mi].json.is_some() {
                        out.push((n.span, Imported::Json));
                    }
                }
            }
        }
    }
    // `implements Checked` on a declaration.
    if res.scopes.iter().any(|s| s.checked.is_some()) {
        for d in all_decls(&a.module) {
            if let Some(Relation {
                target:
                    TypeExpr {
                        kind: TypeExprKind::Name { name, .. },
                        ..
                    },
                ..
            }) = &d.relation
            {
                if name.name == "Checked" {
                    out.push((name.span, Imported::Checked));
                }
            }
        }
    }
    // `implements Json` on a declaration.
    if res.scopes.iter().any(|s| s.json.is_some()) {
        for d in all_decls(&a.module) {
            if let Some(Relation {
                target:
                    TypeExpr {
                        kind: TypeExprKind::Name { name, .. },
                        ..
                    },
                ..
            }) = &d.relation
            {
                if name.name == "Json" {
                    out.push((name.span, Imported::Json));
                }
            }
        }
    }
    out
}

/// The field name span (and text) of a `Date` access `d.weekday`: the access
/// spans the whole expression, and the name is its tail.
fn date_field(s: Span, acc: &crate::pipeline::sema::typed::Access) -> Option<(Span, &'static str)> {
    use crate::pipeline::sema::typed::{Access, DatePart};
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

#[cfg(test)]
mod tests;
