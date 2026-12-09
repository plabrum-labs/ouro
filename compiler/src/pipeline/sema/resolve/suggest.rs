//! "Did you mean" suggestions and message helpers.

use super::*;

/// How a type declaration is described in messages: "record", "enum",
/// "type alias".
pub fn type_kind(head: DeclHead) -> &'static str {
    match head {
        DeclHead::Record => "record",
        DeclHead::Enum => "enum",
        DeclHead::Contract => "contract",
        DeclHead::Module | DeclHead::Posting => "module",
        DeclHead::Impl => "implementation",
        DeclHead::Type => "type alias",
        DeclHead::Def | DeclHead::Property => "function",
        DeclHead::Value => "value",
        DeclHead::Form => "form",
        DeclHead::Macro => "macro",
        DeclHead::Hole => "hole",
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
        if c == name {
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

/// A note for a Python builtin that Ouro provides as a list method.
pub(super) fn python_habit(name: &str) -> Option<String> {
    Some(match name {
        "sorted" => "`sorted` is a list method in Ouro: `xs.sorted(key=fn(x) => ...)`".to_string(),
        "map" | "filter" | "any" | "all" => {
            format!("`{name}` is a list method in Ouro: `xs.{name}(...)`")
        }
        "join" => "`join` is a method of the separator: `\", \".join(parts)`".to_string(),
        "split" => "`split` is a `str` method: `s.split(sep)`".to_string(),
        "strip" => "`strip` is a `str` method: `s.strip()`".to_string(),
        "chars" => "`chars` is a `str` method: `s.chars()`".to_string(),
        "reduce" => "use the list method `fold`: `xs.fold(init, fn(acc, x) => ...)`".to_string(),
        _ => return None,
    })
}
