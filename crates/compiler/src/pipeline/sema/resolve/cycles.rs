//! Cycles among top-level values.

use super::*;

pub(super) type Edge = (FuncId, FuncId, Span);

/// A path from `v` back to `v` over `edges`: the nodes along it (starting
/// at `v`) and the span of the closing edge.
fn find_cycle(n: usize, edges: &[Edge], v: usize) -> Option<(Vec<usize>, Span)> {
    let mut prev: HashMap<usize, (usize, Span)> = HashMap::new();
    let mut queue = std::collections::VecDeque::from([v]);
    let mut back: Option<(usize, Span)> = None;
    'bfs: while let Some(f) = queue.pop_front() {
        for &(from, to, span) in edges {
            if from.0 as usize != f {
                continue;
            }
            let to = to.0 as usize;
            if to == v {
                back = Some((f, span));
                break 'bfs;
            }
            if to < n {
                if let std::collections::hash_map::Entry::Vacant(e) = prev.entry(to) {
                    e.insert((f, span));
                    queue.push_back(to);
                }
            }
        }
    }
    let (last, closing) = back?;
    let mut path = vec![last];
    while *path.last().unwrap() != v {
        path.push(prev[path.last().unwrap()].0);
    }
    path.reverse();
    Some((path, closing))
}

/// Each top-level value that depends on itself over `edges`, except those
/// that already do over `known` (reported before). `value` gives the name
/// of a value and where it is declared, and `None` for other functions.
pub(in crate::pipeline::sema) fn value_cycle_diagnostics(
    res: &Resolution,
    value: impl Fn(FuncId) -> Option<(String, Span)>,
    func_name: impl Fn(FuncId) -> String,
    edges: &[Edge],
    known: &[Edge],
) -> Vec<Diagnostic> {
    let n = res.func_locs.len();
    let mut reported: Vec<Vec<usize>> = Vec::new();
    let mut diags = Vec::new();
    for v in 0..n {
        let Some((name, name_span)) = value(FuncId(v as u32)) else {
            continue;
        };
        if !known.is_empty() && find_cycle(n, known, v).is_some() {
            continue;
        }
        let Some((path, closing)) = find_cycle(n, edges, v) else {
            continue;
        };
        let mut key = path.clone();
        key.sort_unstable();
        if reported.contains(&key) {
            continue;
        }
        reported.push(key);
        let d = if path.len() == 1 {
            Diagnostic::error(closing, format!("`{name}` is used in its own definition"))
                .with_label(name_span, format!("`{name}` is defined here"))
                .with_note("a top-level value can't refer to itself; it is computed once, from other things")
        } else {
            let names: Vec<String> = path
                .iter()
                .chain(std::iter::once(&v))
                .map(|&f| func_name(FuncId(f as u32)))
                .collect();
            Diagnostic::error(closing, format!("`{name}` is defined in terms of itself"))
                .with_label(name_span, format!("`{name}` is defined here"))
                .with_note(format!("the cycle is {}", names.join(" -> ")))
        };
        diags.push(d);
    }
    diags
}
