//! `definition(name)` and compile-time lists: `collect(target, item)` adds
//! to the `collected()` field of the record a top-level value builds.

use ouro_rt::syntax::Kind;
use std::collections::HashMap;

use ouro_rt::macros::Node;

use super::encode::Enc;
use super::expand::Expander;
use crate::driver::diag::Diagnostic;
use crate::driver::source::ModuleInfo;
use crate::pipeline::ast::*;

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

type Contribution = (usize, Expr, Expr, crate::driver::span::Span);

/// What `definition` knows about the use that asked: the contributions so
/// far, and the names of values with unexpanded uses `on` them.
pub(crate) struct Reading<'a> {
    pub contributions: &'a [Contribution],
    pub pending: &'a std::collections::HashSet<String>,
    pub unexpanded: &'a std::collections::HashSet<String>,
    pub deferred: bool,
}

fn locate(
    done: &[Vec<Decl>],
    infos: &[ModuleInfo],
    m: usize,
    asked: &Node,
) -> Result<(usize, String), String> {
    let found = match asked.kind {
        Kind::Name => imported(infos, m, &asked.text)
            .or_else(|| {
                done.get(m)
                    .filter(|ds| ds.iter().any(|d| d.name.name == asked.text))
                    .map(|_| m)
            })
            .map(|t| (t, asked.text.clone())),
        Kind::Field => asked
            .children
            .first()
            .filter(|b| b.kind == Kind::Name)
            .and_then(|b| module_imported(infos, m, &b.text))
            .map(|t| (t, asked.text.clone())),
        _ => return Err("`definition` needs a name, as in `definition(use.on)`".into()),
    };
    found.ok_or_else(|| {
        format!(
            "`definition` reads this module's declarations and imported ones, and `{}` is neither",
            asked.text
        )
    })
}

fn record_in<'a>(
    done: &'a [Vec<Decl>],
    infos: &[ModuleInfo],
    m: usize,
    name: &str,
) -> Option<&'a Decl> {
    let find = |t: usize| {
        done.get(t)?
            .iter()
            .find(|d| d.head == DeclHead::Record && d.name.name == name)
    };
    find(m).or_else(|| find(imported(infos, m, name)?))
}

fn collected_field(record: Option<&Decl>) -> Vec<String> {
    record
        .map(|r| {
            r.members
                .iter()
                .filter_map(|mem| match mem {
                    Member::Field(f) if f.default.as_ref().is_some_and(is_collected) => {
                        Some(f.name.name.clone())
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn value_in(
    done: &[Vec<Decl>],
    infos: &[ModuleInfo],
    m: usize,
    target: &Expr,
) -> Option<(usize, usize)> {
    let (t, name) = match &target.kind {
        ExprKind::Name(n) => {
            if let Some(i) = done.get(m).and_then(|ds| {
                ds.iter()
                    .position(|d| d.head == DeclHead::Value && d.name.name == *n)
            }) {
                return Some((m, i));
            }
            (imported(infos, m, n)?, n.clone())
        }
        ExprKind::Field { base, name } => match &base.kind {
            ExprKind::Name(b) => (module_imported(infos, m, b)?, name.name.clone()),
            _ => return None,
        },
        _ => return None,
    };
    let i = done
        .get(t)?
        .iter()
        .position(|d| d.head == DeclHead::Value && d.name.name == name)?;
    Some((t, i))
}

/// The code of the declaration `asked` names, as module `m` sees it: one of
/// `m`'s already expanded, or one of a module it imports. A
/// value whose record has a `collected()` field comes with what was
/// collected into it so far, unless uses `on` it are still unexpanded.
pub(crate) fn definition(
    done: &[Vec<Decl>],
    infos: &[ModuleInfo],
    m: usize,
    enc: &mut Enc,
    asked: &Node,
    reading: &mut Reading,
) -> Node {
    let error = |msg: String| Node::new(Kind::Error, &msg, vec![asked.clone()], asked.at);
    if asked.kind == Kind::Name && reading.unexpanded.contains(&asked.text) {
        reading.deferred = true;
        return error(format!("`{}` isn't expanded yet", asked.text));
    }
    let (t, name) = match locate(done, infos, m, asked) {
        Ok(found) => found,
        Err(msg) => return error(msg),
    };
    let Some(i) = done
        .get(t)
        .and_then(|ds| ds.iter().position(|d| d.name.name == name))
    else {
        return error(format!(
            "module `{}` has no declaration `{name}`",
            infos[t].name
        ));
    };
    let d = &done[t][i];
    let field = d
        .init
        .as_ref()
        .filter(|_| d.head == DeclHead::Value)
        .and_then(callee_name)
        .and_then(
            |r| match &collected_field(record_in(done, infos, t, r))[..] {
                [f] => Some(f.clone()),
                _ => None,
            },
        );
    let Some(field) = field else {
        return enc.decl(d);
    };
    if reading.pending.contains(&name) {
        reading.deferred = true;
        return error(format!("`{name}` is still being collected into"));
    }
    let items: Vec<Expr> = reading
        .contributions
        .iter()
        .filter(|(cm, target, ..)| value_in(done, infos, *cm, target) == Some((t, i)))
        .map(|(_, _, item, _)| item.clone())
        .collect();
    let mut d = d.clone();
    if let Some(Expr {
        kind: ExprKind::Call { args, .. },
        span,
    }) = &mut d.init
    {
        let span = *span;
        args.push(Arg {
            name: Some(Ident { name: field, span }),
            value: Expr {
                kind: ExprKind::List(items),
                span,
            },
            span,
        });
    }
    enc.decl(&d)
}

fn is_collected(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Call { func, args } if args.is_empty() && matches!(&func.kind, ExprKind::Name(n) if n == "collected"))
}

fn callee_name(e: &Expr) -> Option<&str> {
    let ExprKind::Call { func, .. } = &e.kind else {
        return None;
    };
    match &func.kind {
        ExprKind::Name(n) => Some(n),
        ExprKind::Field { name, .. } => Some(&name.name),
        _ => None,
    }
}

impl Expander<'_> {
    fn value_named(&self, m: usize, target: &Expr) -> Option<(usize, usize)> {
        value_in(&self.done, &self.infos, m, target)
    }

    pub(crate) fn collect(&mut self) {
        let mut order: Vec<(usize, usize)> = Vec::new();
        let mut items: HashMap<(usize, usize), Vec<Expr>> = HashMap::new();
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
            for d in ds.iter_mut().filter(|d| d.head == DeclHead::Record) {
                for m in &mut d.members {
                    if let Member::Field(f) = m {
                        if let Some(e) = f.default.as_mut().filter(|e| is_collected(e)) {
                            e.kind = ExprKind::List(Vec::new());
                        }
                    }
                }
            }
        }
    }

    /// Pass `list` to the `collected()` field of the record value `key` builds.
    fn fill(&mut self, (m, i): (usize, usize), list: Vec<Expr>) {
        let value = &self.done[m][i];
        let Some(init) = value.init.clone() else {
            return;
        };
        let name_span = value.name.span;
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
        let span = self.fresh(init.span);
        let arg = Arg {
            name: Some(Ident {
                name: field.clone(),
                span,
            }),
            value: Expr {
                kind: ExprKind::List(list),
                span: self.fresh(init.span),
            },
            span: self.fresh(init.span),
        };
        let Some(Expr {
            kind: ExprKind::Call { args, .. },
            ..
        }) = &mut self.done[m][i].init
        else {
            return;
        };
        if let Some(given) = args
            .iter()
            .find(|a| a.name.as_ref().is_some_and(|n| n.name == field))
        {
            let at = given.span;
            self.diags.push(Diagnostic::error(
                at,
                format!(
                    "`{field}` is filled by macros (`collected()`), so it can't be passed here"
                ),
            ));
            return;
        }
        args.push(arg);
    }
}
