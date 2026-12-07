//! Resolving the head of a form declaration: the word must be a form
//! imported from the shipped `web` module, and a dotted name must belong to a
//! `group` declared in the same module.

use std::collections::HashMap;

use crate::constructs::orm::resolve::is_model;
use crate::constructs::orm::MODEL_WORD;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::{did_you_mean, ModScope};

/// The words `web` exports as forms.
pub const FORM_WORDS: [&str; 4] = ["group", "detail", "listing", "action"];

/// Whether `word` is one of the form words.
pub fn is_form_word(word: &str) -> bool {
    FORM_WORDS.contains(&word)
}

/// Whether `decl` is a `group` form with a plain (undotted) name: the one
/// kind of form that binds a top-level name.
pub fn is_group(decl: &Decl) -> bool {
    decl.form
        .as_ref()
        .is_some_and(|f| f.word.name == "group" && f.path.parts.len() == 1)
}

/// The errors in the heads of the forms in `decls`, which all belong to the
/// module whose names are `scope`: the word, the shape of the name, the group
/// it belongs to, and members that repeat one another.
pub fn form_diagnostics(decls: &[Decl], scope: &ModScope) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    // Each member seen so far: its group, its name (`None` for the unnamed
    // detail or listing, which is keyed by its word) and where it is.
    let mut seen: HashMap<(String, String), Span> = HashMap::new();
    for decl in decls {
        let Some(form) = &decl.form else { continue };
        let word = &form.word;
        if !scope.forms.contains(&word.name) {
            diags.push(unknown_word(word, scope));
            continue;
        }
        // A model is not a member of a group: its own checks are in `orm`.
        if is_model(decl) {
            continue;
        }
        if crate::constructs::deps::is_dependency(decl) {
            continue;
        }
        let parts = &form.path.parts;
        let mut member: Option<String> = None;
        match (word.name.as_str(), parts.len()) {
            ("group", n) if n > 1 => diags.push(
                Diagnostic::error(decl.name.span, "a group has a plain name").with_note(
                    "members are declared with a dotted name: `action posts.delete(...)`",
                ),
            ),
            ("detail", n) if n > 1 => diags.push(
                Diagnostic::error(decl.name.span, "a detail has no name of its own").with_note(
                    format!(
                        "a group has one detail, at `GET <path>/{{id}}`: write `detail {}`",
                        parts[0].name
                    ),
                ),
            ),
            ("action", 1) => diags.push(
                Diagnostic::error(decl.name.span, "an action needs a name").with_note(format!(
                    "the name is the action's key: write `action {}.<name>`",
                    parts[0].name
                )),
            ),
            ("group", _) => {}
            (_, n) => {
                diags.extend(check_member(decls, scope, &parts[0]));
                if n > 1 {
                    member = Some(parts[1].name.clone());
                }
                let key = (
                    parts[0].name.clone(),
                    member.clone().unwrap_or_else(|| format!(" {}", word.name)),
                );
                match seen.get(&key) {
                    Some(&first) => {
                        let message = match &member {
                            Some(m) => {
                                format!("`{}` already has a member named `{m}`", parts[0].name)
                            }
                            None => {
                                format!("`{}` already has an unnamed {}", parts[0].name, word.name)
                            }
                        };
                        diags.push(
                            Diagnostic::error(decl.name.span, message)
                                .with_label(first, "first declared here")
                                .with_note("member names are unique within a group"),
                        );
                    }
                    None => {
                        seen.insert(key, decl.name.span);
                    }
                }
            }
        }
    }
    diags
}

fn unknown_word(word: &Ident, scope: &ModScope) -> Diagnostic {
    if word.name == MODEL_WORD {
        return Diagnostic::error(word.span, "`model` is a form, but it is not imported")
            .with_note("add `from legacy_orm import model`");
    }
    let message = if is_form_word(&word.name) {
        format!("`{}` is a form, but it is not imported", word.name)
    } else {
        format!("`{}` is not a form; forms come from `web`", word.name)
    };
    let mut d = Diagnostic::error(word.span, message);
    if is_form_word(&word.name) {
        d = d.with_note(format!("add `from legacy_web import {}`", word.name));
    } else if let Some(s) = did_you_mean(&word.name, FORM_WORDS) {
        d = if scope.forms.contains(&s) {
            d.with_note(format!("did you mean `{s}`?"))
        } else {
            d.with_note(format!(
                "did you mean `{s}`? add `from legacy_web import {s}`"
            ))
        };
    } else {
        d = d.with_note(format!("the forms are {}", FORM_WORDS.join(", ")));
    }
    d
}

/// `posts.delete` or an unnamed `detail posts`: `posts` must be a `group`
/// declared in this module.
fn check_member(decls: &[Decl], scope: &ModScope, group: &Ident) -> Option<Diagnostic> {
    if decls
        .iter()
        .any(|d| is_group(d) && d.name.name == group.name)
    {
        return None;
    }
    let mut d = Diagnostic::error(
        group.span,
        format!("`{}` is not a group declared in this module", group.name),
    );
    if scope.imported.contains_key(&group.name) {
        d = d.with_note("a group's members are declared in the module that declares the group");
    } else {
        let groups = decls
            .iter()
            .filter(|d| is_group(d))
            .map(|d| d.name.name.as_str());
        d = match did_you_mean(&group.name, groups) {
            Some(s) => d.with_note(format!("did you mean `{s}`?")),
            None => d.with_note(format!("declare it first: `group {}(...)`", group.name)),
        };
    }
    Some(d)
}
