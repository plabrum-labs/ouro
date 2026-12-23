//! "Did you mean" suggestions and message helpers.

use super::*;

/// How a type declaration is described in messages: "record", "enum",
/// "type alias".
pub fn type_kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Record => "record",
        Kind::Enum => "enum",
        Kind::Contract => "contract",
        Kind::Module => "module",
        Kind::Impl => "implementation",
        Kind::Type => "type alias",
        Kind::Def | Kind::Property => "function",
        Kind::Value => "value",
        Kind::Use => "form",
        Kind::Macro => "macro",
        _ => "hole",
    }
}

/// Whether `decl` is a record directly over a Rust type (`int`, `str`, `list`).
pub fn over_rust(decl: v::DeclParts) -> bool {
    decl.kind() == Kind::Record
        && matches!(
            decl.value(),
            Some(v::TypeExpr::TName(t)) if t.name().text().starts_with(crate::constructs::rust::PREFIX)
        )
}

/// [`type_kind`] of a declaration; a record directly over a Rust type is a
/// "built-in type".
pub fn decl_kind(decl: v::DeclParts) -> &'static str {
    if over_rust(decl) {
        "built-in type"
    } else {
        type_kind(decl.kind())
    }
}

/// The one obviously closest candidate, if any: same letters ignoring
/// case, or within a small edit distance and strictly closer than every
/// other candidate.
pub fn did_you_mean<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let lower = name.to_lowercase();
    let mut best: Option<(usize, &str)> = None;
    let mut tie = false;
    for c in candidates {
        if c == name || (c.starts_with('_') && !name.starts_with('_')) {
            continue;
        }
        let d = if c.to_lowercase() == lower {
            0
        } else {
            edit_distance(name, c)
        };
        match best {
            Some((bd, bc)) if d == bd && bc != c => tie = true,
            Some((bd, _)) if d >= bd => {}
            _ => {
                best = Some((d, c));
                tie = false;
            }
        }
    }
    let (d, c) = best?;
    let limit = (name.chars().count() / 3).max(1);
    (d <= limit && !tie).then(|| c.to_string())
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// A note for a Python builtin that Ouro provides as a method.
pub(super) fn python_habit(name: &str) -> Option<String> {
    crate::constructs::strings::habits::free_function_note(name)
        .or_else(|| crate::constructs::lists::habits::free_function_note(name))
}
