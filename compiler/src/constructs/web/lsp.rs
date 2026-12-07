//! Hover and go-to-definition on form declarations: the head word, the group
//! and member names, and the settings.

use crate::driver::span::Span;
use crate::lsp::nav::Found;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::Analysis;

use super::check::is_group;
use super::listing_filters::FilterSpecKind;

/// A valid form declaration (its word is imported from `web`).
fn forms(a: &Analysis) -> impl Iterator<Item = (FuncId, &Decl, &FormHead)> {
    let res = &a.typed.res;
    (0..res.func_locs.len()).filter_map(move |i| {
        let f = FuncId(i as u32);
        let decl = res.func_decl(&a.module, f);
        let form = decl.form.as_ref()?;
        let known = res.scopes[res.func_module(f)]
            .forms
            .contains(&form.word.name)
            && !crate::constructs::deps::is_dependency(decl);
        known.then_some((f, decl, form))
    })
}

/// The spans this module can describe: head words, group and member names,
/// and settings.
pub fn names(a: &Analysis) -> Vec<Span> {
    let mut out = Vec::new();
    for (_, decl, form) in forms(a) {
        out.push(form.word.span);
        out.extend(form.path.parts.iter().map(|p| p.span));
        out.extend(
            decl.params
                .iter()
                .flatten()
                .filter(|p| p.default.is_some())
                .map(|p| p.name.span),
        );
    }
    out
}

/// What the form name or word at `span` is, if it is one.
pub fn describe(a: &Analysis, span: Span) -> Option<Found> {
    let res = &a.typed.res;
    for (f, decl, form) in forms(a) {
        let word = form.word.name.as_str();
        let found = |hover: String, definition: Option<Span>| {
            Some(Found {
                span,
                hover: Some(hover),
                definition,
            })
        };
        if span == form.word.span {
            let web = res
                .modules
                .iter()
                .find(|m| m.library && m.name == "legacy_web");
            return found(
                format!("form {word} (from web)\n\n{}", word_doc(word)),
                web.map(|m| Span::point(m.file, 0)),
            );
        }
        if let Some(p) = decl
            .params
            .iter()
            .flatten()
            .find(|p| p.default.is_some() && p.name.span == span)
        {
            return found(setting_hover(a, f, decl, word, &p.name.name)?, Some(span));
        }
        let parts = &form.path.parts;
        let group = group_of(a, f, decl);
        let group_decl = group.map(|g| res.func_decl(&a.module, g));
        if is_group(decl) {
            if span == parts[0].span {
                let path = group_path(a, f);
                return found(
                    format!(
                        "group {}(path=..., load=...)\n\nThe URL prefix of its endpoints is {path}.",
                        decl.name.name
                    ),
                    Some(span),
                );
            }
            continue;
        }
        let member = parts.get(1).map_or(parts[0].span, |p| p.span);
        if span == member {
            let name = parts.get(1).map(|p| p.name.as_str());
            return found(
                member_hover(a, f, decl, word, name, group),
                group_decl.map(|d| d.name.span),
            );
        }
        if span == parts[0].span {
            let path = group.map_or_else(|| "its group".to_string(), |g| group_path(a, g));
            return found(
                format!(
                    "group {}\n\nThe URL prefix of its endpoints is {path}.",
                    parts[0].name
                ),
                group_decl.map(|d| d.name.span),
            );
        }
    }
    None
}

fn word_doc(word: &str) -> &'static str {
    match word {
        "group" => "A URL prefix, and how to load the object its members work on.",
        "detail" => "Shows one object: `GET <path>/<id>`.",
        "listing" => "Lists many objects, one page at a time: `POST <path>/query`.",
        "action" => {
            "Does something to an object, or to the group: `POST <path>/<id>/actions/<name>`."
        }
        _ => "",
    }
}

/// The group declaration that `decl` belongs to, in the same module.
fn group_of(a: &Analysis, f: FuncId, decl: &Decl) -> Option<FuncId> {
    let res = &a.typed.res;
    let name = &decl.form.as_ref()?.path.parts[0].name;
    forms(a)
        .find(|(g, d, _)| {
            is_group(d) && d.name.name == *name && res.func_module(*g) == res.func_module(f)
        })
        .map(|(g, _, _)| g)
}

/// The group's path as written, quoted, or a placeholder.
fn group_path(a: &Analysis, g: FuncId) -> String {
    match a.typed.groups.get(&g).and_then(|i| i.path.as_ref()) {
        Some(p) => format!("`\"{p}\"`"),
        None => "its `path`".to_string(),
    }
}

/// The path of the group, for an endpoint line (`/posts`, or `<path>`).
fn endpoint_prefix(a: &Analysis, group: Option<FuncId>) -> String {
    group
        .and_then(|g| a.typed.groups.get(&g))
        .and_then(|i| i.path.clone())
        .unwrap_or_else(|| "<path>".to_string())
}

/// Kind, endpoint and signature of a detail, listing or action.
fn member_hover(
    a: &Analysis,
    f: FuncId,
    decl: &Decl,
    word: &str,
    name: Option<&str>,
    group: Option<FuncId>,
) -> String {
    let prefix = endpoint_prefix(a, group);
    let object = decl
        .params
        .iter()
        .flatten()
        .next()
        .is_some_and(|p| p.ty.is_none() && p.default.is_none());
    // The same routes as codegen's group dispatch.
    let (method, route) = match (name, object, word) {
        (None, _, "listing") => ("POST", "/query".to_string()),
        (Some(n), _, "listing") => ("POST", format!("/{n}/query")),
        (None, _, _) => ("GET", "/<id>".to_string()),
        (Some(n), true, _) => ("POST", format!("/<id>/actions/{n}")),
        (Some(n), false, _) => ("POST", format!("/actions/{n}")),
    };
    let sig = a.typed.sigs[f.0 as usize].as_ref();
    let params: Vec<String> = decl
        .params
        .iter()
        .flatten()
        .map(|p| {
            if p.default.is_some() {
                return format!("{}=...", p.name.name);
            }
            match sig.and_then(|s| s.params.iter().find(|q| q.name == p.name.name)) {
                Some(q) if !q.ty.is_error() => format!("{}: {}", p.name.name, q.ty),
                _ => p.name.name.clone(),
            }
        })
        .collect();
    let mut head = format!(
        "{word} {}({})",
        decl.form
            .as_ref()
            .map_or(String::new(), |f| f.path.dotted()),
        params.join(", ")
    );
    if let Some(s) = sig {
        head.push_str(&format!(" -> {}", s.ret));
        if !s.raises.is_empty() {
            let names: Vec<String> = s.raises.iter().map(|t| t.to_string()).collect();
            head.push_str(&format!(" raises {}", names.join(" | ")));
        }
    }
    let mut out = format!("{head}\n\n{word} endpoint: {method} {prefix}{route}");
    for note in crate::constructs::deps::lsp::parameter_notes(a, f, decl) {
        out.push_str(&format!("\n\n{note}"));
    }
    if let Some(line) = crate::constructs::guards::lsp::guards_line(a, f) {
        out.push_str(&format!("\n\n{line}"));
    }
    if let Some(errors) = crate::constructs::guards::lsp::errors_section(a, f) {
        out.push_str(&format!("\n\n{errors}"));
    }
    out
}

/// What a setting does, and its type.
fn setting_hover(a: &Analysis, f: FuncId, decl: &Decl, word: &str, name: &str) -> Option<String> {
    if name == "guards" {
        return Some(crate::constructs::guards::lsp::setting_hover());
    }
    if is_group(decl) {
        return match name {
            "path" => Some("path: str\n\nThe URL prefix of the group's endpoints.".into()),
            "load" => {
                let info = a.typed.groups.get(&f);
                let deps = info.map(|i| i.load_deps.clone()).unwrap_or_default();
                let ty = info.and_then(|i| i.load.as_ref()).map_or_else(
                    || "fn(id) -> object".to_string(),
                    |(id, obj)| {
                        let mut params: Vec<String> =
                            deps.iter().map(ToString::to_string).collect();
                        params.push(id.to_string());
                        format!("fn({}) -> {obj}", params.join(", "))
                    },
                );
                let note = if deps.is_empty() {
                    ""
                } else {
                    " Its parameters before the id are dependencies."
                };
                Some(format!(
                    "load: {ty}\n\nFinds the object from the id in the path. Its return type is the group's object.{note}"
                ))
            }
            _ => None,
        };
    }
    match (word, name) {
        ("action", "available") => Some(
            "available: bool\n\nWhen false the action answers 403 `ActionUnavailable`.".into(),
        ),
        ("action", "disabled") => Some(
            "disabled: str | None\n\nA reason the action can't be done now: it answers 409 `ActionDisabled`. `None` allows it."
                .into(),
        ),
        ("listing", "sort") => Some(sort_hover(a, f)),
        ("listing", "search") => Some(search_hover(a, f)),
        ("listing", "filters") => Some(filters_hover(a, f)),
        _ => None,
    }
}

/// What a listing's `sort=` does: the default order and the columns a request
/// may sort by.
fn sort_hover(a: &Analysis, f: FuncId) -> String {
    let cols = a.typed.listing_sorts.get(&f).filter(|c| !c.is_empty());
    let Some(cols) = cols else {
        return "sort: list of columns\n\nThe default order of the listing and the columns a request may sort by. The listing must return a query."
            .to_string();
    };
    let show = |c: &crate::constructs::orm::columns::ColumnRef, desc: bool| {
        let mut name = c.path.clone();
        name.push(c.field.clone());
        let name = name.join(".");
        if desc {
            format!("{name} DESC")
        } else {
            name
        }
    };
    let order: Vec<String> = cols.iter().map(|c| show(c, c.desc)).collect();
    let allowed: Vec<String> = cols
        .iter()
        .map(|c| format!("`{}`", show(c, false)))
        .collect();
    format!(
        "sort: list of columns\n\nDefault order: ORDER BY {}, then the id.\n\nA request may sort by {} in `sorts` (a leading `-` is descending). The sort, the page and the count run in SQL.",
        order.join(", "),
        allowed.join(", ")
    )
}

/// What a listing's `search=` does: the columns, the matching rule, the rank
/// and the request key.
fn search_hover(a: &Analysis, f: FuncId) -> String {
    let cols = a.typed.listing_searches.get(&f).filter(|c| !c.is_empty());
    let head = match cols {
        None => "search: list of string columns\n\nThe columns a request's `search` looks in. The listing must return a query."
            .to_string(),
        Some(cols) => {
            let names: Vec<String> = cols
                .iter()
                .map(|c| {
                    let mut name = c.path.clone();
                    name.push(c.field.clone());
                    format!("`{}`", name.join("."))
                })
                .collect();
            format!("search: list of string columns\n\nSearches {}.", names.join(", "))
        }
    };
    format!(
        "{head}\n\nA row matches a column when the column contains the text, ignoring case (ASCII letters only). A NULL column doesn't match. Rows matching more columns come first, ahead of any sort order.\n\nThe request key is `search`: a string or null, and empty means no search. A listing with no search columns answers 422 to a `search`."
    )
}

/// What a listing's `filters=` does: each column with the filters it accepts,
/// the request key, and how problems are reported.
fn filters_hover(a: &Analysis, f: FuncId) -> String {
    let cols = a.typed.listing_filters.get(&f).filter(|c| !c.is_empty());
    let head = match cols {
        None => "filters: list of columns\n\nThe columns a request may filter by.".to_string(),
        Some(cols) => {
            let lines: Vec<String> = cols
                .iter()
                .map(|(c, spec)| {
                    let mut name = c.path.clone();
                    name.push(c.field.clone());
                    let mut kinds: Vec<&str> = match spec.kind {
                        FilterSpecKind::Text => vec!["text", "enum"],
                        FilterSpecKind::Enum(_) | FilterSpecKind::Ids { .. } => vec!["enum"],
                        FilterSpecKind::Range { .. } => vec!["range"],
                        FilterSpecKind::Date | FilterSpecKind::DateTime => vec!["date"],
                        FilterSpecKind::Boolean => vec!["boolean"],
                    };
                    if spec.nullable {
                        kinds.push("null");
                    }
                    let kinds: Vec<String> = kinds.iter().map(|k| format!("`{k}`")).collect();
                    format!("- `{}`: {}", name.join("."), kinds.join(", "))
                })
                .collect();
            format!(
                "filters: list of columns\n\nA request may filter by:\n{}",
                lines.join("\n")
            )
        }
    };
    format!(
        "{head}\n\nThe request key is `filters`, a list of objects such as `{{\"type\": \"text\", \"column\": \"text\", \"operation\": \"contains\", \"value\": \"ouro\"}}`, where `column` is the dotted path (such as `author.handle`). Filters on several columns are ANDed. Every problem in a request goes into one 422, and the messages say what would have been accepted."
    )
}
