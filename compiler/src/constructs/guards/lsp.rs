//! Hover for guards: the `guards=` setting, a guard function's parameters,
//! and the guard chain and error list of a member.

use crate::pipeline::sema::resolve::FuncId;
use crate::Analysis;

const SETTING_DOC: &str = "guards: list of functions\n\nFunctions that run before the endpoint, after the request decodes and before `load`. A guard returns `None` and refuses by raising an error that has a `status`. Guards listed on the Router run first, then the group's, then the member's; one listed twice runs once. Their parameters are injected like a dependency's.";

/// Hover for the `guards=` setting of a group or member.
pub fn setting_hover() -> String {
    SETTING_DOC.to_string()
}

/// `name`, or `module.name` when `f` is declared in another module.
fn qualified(a: &Analysis, own: FuncId, f: FuncId) -> String {
    let name = &a.typed.res.func_decl(&a.module, f).name.name;
    let m = a.typed.res.func_module(f);
    if m == a.typed.res.func_module(own) {
        name.clone()
    } else {
        format!("{}.{name}", a.typed.res.modules[m].name)
    }
}

/// The member's guards: the union over every Router site serving it, in
/// order of first appearance.
pub fn chain(a: &Analysis, member: FuncId) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in 0..a.typed.deps.sites.len().max(1) {
        for &g in a.typed.deps.guards.get(&(s, member)).into_iter().flatten() {
            let name = qualified(a, member, g);
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// The "Guards" line of a member hover, if it has guards.
pub fn guards_line(a: &Analysis, member: FuncId) -> Option<String> {
    let names = chain(a, member);
    (!names.is_empty()).then(|| format!("Guards: {}", names.join(", ")))
}

/// The "Errors" section of a member hover: the union over every Router site
/// serving it, sorted by status then name.
pub fn errors_section(a: &Analysis, member: FuncId) -> Option<String> {
    let mut list: Vec<&super::errors::EndpointError> = (0..a.typed.deps.sites.len().max(1))
        .filter_map(|s| a.typed.deps.errors.get(&(s, member)))
        .flatten()
        .collect();
    list.sort();
    list.dedup();
    if list.is_empty() {
        return None;
    }
    let lines: Vec<String> = list
        .iter()
        .map(|e| format!("- {} {}", e.status, e.name))
        .collect();
    Some(format!("Errors:\n{}", lines.join("\n")))
}

/// Notes for guard `f`: what provides each of its parameters, by the first
/// member that runs it. Appended to `base`, the ordinary hover.
pub fn hover(a: &Analysis, f: FuncId, base: Option<String>) -> Option<String> {
    let mut out = base?;
    let Some(((site, _), _)) = a
        .typed
        .deps
        .guards
        .iter()
        .filter(|(_, c)| c.contains(&f))
        .min_by_key(|((s, m), _)| (*s, m.0))
    else {
        return Some(out);
    };
    let Some(sig) = a.typed.sigs[f.0 as usize].as_ref() else {
        return Some(out);
    };
    let member = a
        .typed
        .deps
        .guards
        .iter()
        .filter(|((s, _), c)| s == site && c.contains(&f))
        .map(|((_, m), _)| *m)
        .min_by_key(|m| m.0)?;
    let plan = a.typed.deps.plans.get(&(*site, member))?;
    let mut notes: Vec<String> = Vec::new();
    for p in &sig.params {
        let provider = plan.iter().copied().find(|&d| {
            a.typed.sigs[d.0 as usize]
                .as_ref()
                .is_some_and(|q| q.ret == p.ty)
        });
        let note = match provider {
            Some(d) => format!(
                "`{}` comes from the dependency `{}`.",
                p.name,
                qualified(a, f, d)
            ),
            None if p.ty.to_string() == "Request" => {
                format!("`{}` is the request itself.", p.name)
            }
            None => continue,
        };
        notes.push(note);
    }
    for n in notes {
        out.push_str(&format!("\n\n{n}"));
    }
    Some(out)
}
