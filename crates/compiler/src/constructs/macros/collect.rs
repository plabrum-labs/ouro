//! `definition(name)` and compile-time lists: `collect(target, item)` adds
//! to the `collected()` field of the record a top-level value builds.

use std::collections::HashMap;

use ouro_syntax::macros::Node as Wire;
use ouro_syntax::{view as v, Kind, Node};

use super::boundary::Enc;
use super::expand::{name_of, Expander};
use crate::constructs::imports::ImportKind;
use crate::driver::diag::Diagnostic;
use crate::driver::source::ModuleInfo;

fn imported(infos: &[ModuleInfo], m: usize, name: &str) -> Option<usize> {
    infos[m]
        .imports
        .iter()
        .find_map(|li| match &li.import.kind {
            ImportKind::From { names, .. } if names.iter().any(|n| n.name == name) => li.target,
            _ => None,
        })
}

fn module_imported(infos: &[ModuleInfo], m: usize, dotted: &str) -> Option<usize> {
    infos[m]
        .imports
        .iter()
        .find_map(|li| match &li.import.kind {
            ImportKind::Module(p) if p.dotted() == dotted => li.target,
            _ => None,
        })
}

type Contribution = (usize, Node, Node, crate::driver::span::Span);

/// What `definition` knows about the use that asked: the contributions so
/// far, and the names of values with unexpanded uses `on` them.
pub(crate) struct Reading<'a> {
    pub contributions: &'a [Contribution],
    pub pending: &'a std::collections::HashSet<String>,
    pub unexpanded: &'a std::collections::HashSet<String>,
    pub made_by: &'a [HashMap<String, Node>],
    pub own_on: Option<String>,
    pub deferred: bool,
}

/// `m.x` of a macro's `definition(m.x)`: the module part and the name. `m` is a
/// module, or a name imported from or declared in one: `x` is read there.
fn attr_parts(asked: &Wire) -> Option<(&Wire, &Wire)> {
    match &asked.children[..] {
        [base, name] if asked.kind == Kind::Attr && base.kind == Kind::Name => Some((base, name)),
        _ => None,
    }
}

fn locate(
    done: &[Vec<Node>],
    made_by: &[HashMap<String, Node>],
    infos: &[ModuleInfo],
    m: usize,
    asked: &Wire,
) -> Result<(usize, String), String> {
    let found = match asked.kind {
        Kind::Name => imported(infos, m, &asked.text)
            .or_else(|| {
                let declared = done.get(m)?.iter().any(|d| name_of(d) == asked.text)
                    || made_by.get(m)?.contains_key(&asked.text);
                declared.then_some(m)
            })
            .map(|t| (t, asked.text.clone())),
        Kind::Attr => attr_parts(asked).and_then(|(b, n)| {
            let module = module_imported(infos, m, &b.text)
                .or_else(|| imported(infos, m, &b.text))
                .or_else(|| {
                    let declared = done.get(m)?.iter().any(|d| name_of(d) == b.text)
                        || made_by.get(m)?.contains_key(&b.text);
                    declared.then_some(m)
                })?;
            Some((module, n.text.clone()))
        }),
        _ => return Err("`definition` needs a name, as in `definition(use.on)`".into()),
    };
    let shown = attr_parts(asked).map_or(&asked.text, |(_, n)| &n.text);
    found.ok_or_else(|| {
        format!(
            "`definition` reads this module's declarations and imported ones, and `{shown}` is neither"
        )
    })
}

fn record_in<'a>(
    done: &'a [Vec<Node>],
    infos: &[ModuleInfo],
    m: usize,
    name: &str,
) -> Option<&'a Node> {
    let find = |t: usize| {
        done.get(t)?
            .iter()
            .find(|d| d.kind == Kind::Record && name_of(d) == name)
    };
    find(m).or_else(|| find(imported(infos, m, name)?))
}

fn collected_field(record: Option<&Node>) -> Vec<String> {
    record
        .map(|r| {
            r.part("members")
                .parts("items")
                .iter()
                .filter(|f| f.kind == Kind::Field && is_collected(f.part("default")))
                .map(|f| f.part("name").text.to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn value_in(
    done: &[Vec<Node>],
    infos: &[ModuleInfo],
    m: usize,
    target: &Node,
) -> Option<(usize, usize)> {
    let (t, name) = match target.kind {
        Kind::Name => {
            let n = &*target.text;
            if let Some(i) = done.get(m).and_then(|ds| {
                ds.iter()
                    .position(|d| d.kind == Kind::Value && name_of(d) == n)
            }) {
                return Some((m, i));
            }
            (imported(infos, m, n)?, n.to_string())
        }
        Kind::Attr => {
            let base = target.part("base");
            if base.kind != Kind::Name {
                return None;
            }
            let name = target.part("name").text.to_string();
            (module_imported(infos, m, &base.text)?, name)
        }
        _ => return None,
    };
    let i = done
        .get(t)?
        .iter()
        .position(|d| d.kind == Kind::Value && name_of(d) == name)?;
    Some((t, i))
}

/// The code of the declaration `asked` names, as module `m` sees it: one of
/// `m`'s already expanded, or one of a module it imports. A
/// value whose record has a `collected()` field comes with what was
/// collected into it so far, unless uses `on` it are still unexpanded. A
/// name a macro use made is answered as a pair: the declaration (absent
/// when only the use declares it) and the use as written. `m` is the module
/// of the use, unless `asked` was written in another file's code.
pub(crate) fn definition(
    done: &[Vec<Node>],
    infos: &[ModuleInfo],
    m: usize,
    enc: &mut Enc,
    asked: &Wire,
    reading: &mut Reading,
) -> Wire {
    enc.claim_own();
    let m = enc
        .file_of(asked.at)
        .and_then(|f| infos.iter().position(|i| i.file == f))
        .unwrap_or(m);
    let error = |msg: String| Wire::new(Kind::Error, &msg, vec![asked.clone()], asked.at);
    if asked.kind == Kind::Name && reading.unexpanded.contains(&asked.text) {
        reading.deferred = true;
        return error(format!("`{}` isn't expanded yet", asked.text));
    }
    let (t, name) = match locate(done, reading.made_by, infos, m, asked) {
        Ok(found) => found,
        Err(msg) => return error(msg),
    };
    let made_by = reading.made_by.get(t).and_then(|b| b.get(&name));
    let paired = |enc: &mut Enc, decl: Option<&Node>| {
        let decl = decl.map_or_else(|| Wire::leaf(Kind::Absent, "", -1), |d| enc.wire(d));
        let Some(u) = made_by else { return decl };
        let used = enc.wire(u);
        Wire::new(Kind::Pair, "", vec![decl, used], asked.at)
    };
    let Some(i) = done
        .get(t)
        .and_then(|ds| ds.iter().position(|d| name_of(d) == name))
    else {
        if made_by.is_some() {
            return paired(enc, None);
        }
        return error(format!(
            "module `{}` has no declaration `{name}`",
            infos[t].name
        ));
    };
    let d = &done[t][i];
    let field = Some(d.part("init"))
        .filter(|_| d.kind == Kind::Value)
        .and_then(callee_name)
        .and_then(
            |r| match &collected_field(record_in(done, infos, t, r))[..] {
                [f] => Some(f.clone()),
                _ => None,
            },
        );
    let Some(field) = field else {
        return paired(enc, Some(d));
    };
    if reading.own_on.as_deref() == Some(&name) {
        return paired(enc, Some(d));
    }
    if reading.pending.contains(&name) {
        reading.deferred = true;
        return error(format!("`{name}` is still being collected into"));
    }
    let items: Vec<Node> = reading
        .contributions
        .iter()
        .filter(|(cm, target, ..)| value_in(done, infos, *cm, target) == Some((t, i)))
        .map(|(_, _, item, _)| item.clone())
        .collect();
    let mut d = d.clone();
    let init = d.part_mut("init");
    if init.kind == Kind::Call {
        let span = init.span;
        let mut args = init.parts("args").to_vec();
        let name = Node::leaf(Kind::Name, &field, span);
        args.push(v::Arg::new(span, Some(name), v::List::new(span, items)));
        init.set_parts("args", args);
    }
    paired(enc, Some(&d))
}

fn is_collected(e: &Node) -> bool {
    e.kind == Kind::Call
        && e.parts("args").is_empty()
        && e.part("func").kind == Kind::Name
        && &*e.part("func").text == "collected"
}

fn callee_name(e: &Node) -> Option<&str> {
    if e.kind != Kind::Call {
        return None;
    }
    let func = e.part("func");
    match func.kind {
        Kind::Name => Some(&func.text),
        Kind::Attr => Some(&func.part("name").text),
        _ => None,
    }
}

impl Expander<'_> {
    fn value_named(&self, m: usize, target: &Node) -> Option<(usize, usize)> {
        value_in(&self.done, &self.infos, m, target)
    }

    pub(crate) fn collect(&mut self) {
        let mut order: Vec<(usize, usize)> = Vec::new();
        let mut items: HashMap<(usize, usize), Vec<Node>> = HashMap::new();
        for (m, target, item, use_span) in std::mem::take(&mut self.contributions) {
            let Some(key) = self.value_named(m, &target) else {
                self.diags.push(
                    Diagnostic::error(
                        target.span,
                        "`collect` adds to a top-level value, and this isn't one",
                    )
                    .with_label(use_span, "in this macro use"),
                );
                continue;
            };
            if !items.contains_key(&key) {
                order.push(key);
            }
            items.entry(key).or_default().push(item);
        }
        for key in order {
            let list = items.remove(&key).unwrap_or_default();
            self.fill(key, list);
        }
        for ds in &mut self.done {
            for d in ds.iter_mut().filter(|d| d.kind == Kind::Record) {
                for f in d.part_mut("members").parts_mut("items") {
                    if f.kind == Kind::Field && is_collected(f.part("default")) {
                        let span = f.part("default").span;
                        *f.part_mut("default") = v::List::new(span, Vec::new());
                    }
                }
            }
        }
    }

    /// Pass `list` to the `collected()` field of the record value `key` builds.
    fn fill(&mut self, (m, i): (usize, usize), list: Vec<Node>) {
        let value = &self.done[m][i];
        let init = value.part("init").clone();
        if init.is_absent() {
            return;
        }
        let name_span = value.part("name").span;
        let record = callee_name(&init).and_then(|n| record_in(&self.done, &self.infos, m, n));
        let fields = collected_field(record);
        let [field] = &fields[..] else {
            let msg = if fields.is_empty() {
                "macros add to this value, but the record it builds has no `collected()` field"
            } else {
                "macros add to this value, but its record has more than one `collected()` field"
            };
            self.diags.push(
                Diagnostic::error(name_span, msg)
                    .with_note("give the record one field like `items: list[T] = collected()`"),
            );
            return;
        };
        let field = field.clone();
        if init.kind != Kind::Call {
            return;
        }
        let given = init.parts("args").iter().find(|a| {
            let n = a.part("name");
            !n.is_absent() && *n.text == *field
        });
        if let Some(given) = given {
            self.diags.push(Diagnostic::error(
                given.span,
                format!(
                    "`{field}` is filled by macros (`collected()`), so it can't be passed here"
                ),
            ));
            return;
        }
        let name = Node::leaf(Kind::Name, &field, self.fresh(init.span));
        let list = v::List::new(self.fresh(init.span), list);
        let arg = v::Arg::new(self.fresh(init.span), Some(name), list);
        let init = self.done[m][i].part_mut("init");
        let mut args = init.parts("args").to_vec();
        args.push(arg);
        init.set_parts("args", args);
    }
}
