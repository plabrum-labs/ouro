//! What a macro returned: wire nodes → the syntax tree, checked against
//! the schema, with each `at` mapped back to a span.

use std::collections::{HashMap, HashSet};

use ouro_rt::macros::Node;
use ouro_rt::syntax::{self, Card, Kind, Slot};

use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::{lift, Decl, Expr, Stmt};

/// Where a node a macro made came from.
#[derive(Clone, Debug)]
pub struct Expansion {
    pub macro_name: String,
    /// For a node at the use: the macro code that made it.
    pub code: Option<Span>,
    /// For a node in the macro's own code (its `quote:`): the use.
    pub at_use: Option<Span>,
    /// The operator of an `and` or `or` the macro replaced.
    pub op_span: Option<Span>,
    /// Copied from the default hook of this contract, not made by a macro.
    pub contract: bool,
}

pub(crate) struct Dec<'a> {
    pub spans: &'a [Span],
    pub used: HashSet<usize>,
    pub use_span: Span,
    pub next_mark: &'a mut u32,
    pub expansions: &'a mut HashMap<Span, Expansion>,
    pub expansion: Expansion,
    /// The macro's file and its text; `None` for the built-in macros, whose
    /// code stands at the use.
    pub macro_src: Option<(FileId, &'a str)>,
    pub diags: Vec<Diagnostic>,
}

/// What a slot or a place holds, for checking what a macro put there.
#[derive(Clone, Copy)]
struct Want {
    accepts: fn(Kind) -> bool,
    desc: &'static str,
}

impl Want {
    fn of(slot: &Slot) -> Want {
        Want {
            accepts: slot.accepts,
            desc: slot.desc,
        }
    }

    fn expr() -> Want {
        Want {
            accepts: <syntax::view::Expr as syntax::View>::accepts,
            desc: "an expression",
        }
    }

    fn stmt() -> Want {
        Want {
            accepts: <syntax::view::Stmt as syntax::View>::accepts,
            desc: "a statement",
        }
    }

    fn member() -> Want {
        Want {
            accepts: <syntax::view::Member as syntax::View>::accepts,
            desc: "a declaration",
        }
    }

    fn holds_stmts(self) -> bool {
        (self.accepts)(Kind::Pass)
    }

    fn holds_members(self) -> bool {
        (self.accepts)(Kind::Field)
    }

    /// What stands in for a node that failed, so its parent still has the
    /// shape it needs.
    fn stand_in(self, span: Span) -> Option<syntax::Node> {
        [Kind::ErrorExpr, Kind::StmtError, Kind::TError, Kind::PError]
            .into_iter()
            .find(|k| (self.accepts)(*k))
            .map(|k| syntax::Node::leaf(k, "", span))
    }
}

impl Dec<'_> {
    fn fresh(&mut self, span: Span) -> Span {
        *self.next_mark += 1;
        span.marked(*self.next_mark)
    }

    pub(crate) fn span(&mut self, at: i64) -> Span {
        if at == ouro_rt::macros::USER {
            let s = self.fresh(self.use_span);
            let mut origin = self.expansion.clone();
            origin.at_use = Some(self.use_span);
            self.expansions.insert(s, origin);
            return s;
        }
        if at >= 0 && (at as usize) < self.spans.len() {
            let s = self.spans[at as usize];
            if self.used.insert(at as usize) {
                return s;
            }
            let copy = self.fresh(s);
            if let Some(x) = self.expansions.get(&s).cloned() {
                self.expansions.insert(copy, x);
            }
            return copy;
        }
        let mut origin = self.expansion.clone();
        let s = match self.macro_src {
            Some((file, text)) if at < 0 => {
                let start = ((-at - 1) as usize).min(text.len());
                let word = text[start..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(text.len() - start);
                origin.at_use = Some(self.use_span);
                self.fresh(Span::new(
                    file,
                    start,
                    start + word.max(1).min(text.len() - start),
                ))
            }
            _ => self.fresh(self.use_span),
        };
        self.expansions.insert(s, origin);
        s
    }

    fn report(&mut self, at: i64, message: String) {
        let span = self.span(at);
        self.diags.push(Diagnostic::error(span, message));
    }

    fn bad(&mut self, n: &Node, expected: &str) {
        let msg = format!(
            "macro `{}` made a `{}` node where {expected} goes",
            self.expansion.macro_name, n.kind
        );
        self.report(n.at, msg);
    }

    /// An `error` node: report it where it points.
    pub(crate) fn error_node(&mut self, n: &Node) {
        let at = n.children.first().map_or(n.at, |c| c.at);
        let span = if at == -1 {
            self.use_span
        } else {
            self.span(at)
        };
        self.diags.push(Diagnostic::error(span, n.text.clone()));
    }

    /// `n` as a tree node of a kind `want` takes, or `None` (reported) when
    /// it is wrong.
    fn take(&mut self, n: &Node, want: Want) -> Option<syntax::Node> {
        if n.kind == Kind::Error {
            self.error_node(n);
            return None;
        }
        if want.holds_stmts() && super::is_expr_kind(n.kind) {
            let inner = self.take(n, Want::expr())?;
            let span = inner.span;
            return Some(syntax::Node::new(Kind::ExprStmt, "", vec![inner], span));
        }
        if (want.accepts)(Kind::TName) && !(want.accepts)(n.kind) {
            if let Some(t) = expr_as_type(n) {
                return self.take(&t, want);
            }
        }
        if !(want.accepts)(n.kind) {
            self.bad(n, want.desc);
            return None;
        }
        let name = &self.expansion.macro_name;
        let info = n.kind.info();
        if info.text.is_none() && !n.text.is_empty() {
            let msg = format!("macro `{name}` gave a `{}` node text", n.kind);
            self.report(n.at, msg);
            return None;
        }
        let Some(layout) = info.layout(n.children.len()) else {
            let fixed = info.slots.iter().filter(|s| s.card != Card::Many).count();
            let more = info.slots.iter().any(|s| s.card == Card::Many);
            let msg = format!(
                "macro `{name}` made a `{}` node of {} parts, where it has {}{fixed}",
                n.kind,
                n.children.len(),
                if more { "at least " } else { "" },
            );
            self.report(n.at, msg);
            return None;
        };
        let span = self.span(n.at);
        let mut kids = Vec::with_capacity(n.children.len());
        for (c, slot) in n.children.iter().zip(layout) {
            let want = Want::of(slot);
            if slot.card == Card::Many {
                self.items(c, want, &mut kids);
                continue;
            }
            if c.kind == Kind::Absent && slot.card == Card::Opt {
                kids.push(syntax::Node::absent(span));
                continue;
            }
            match self.take(c, want) {
                Some(x) => kids.push(x),
                None => match want.stand_in(span) {
                    Some(x) => kids.push(x),
                    None if slot.card == Card::Opt => kids.push(syntax::Node::absent(span)),
                    None => return None,
                },
            }
        }
        Some(syntax::Node::new(n.kind, &n.text, kids, span))
    }

    /// The items `c` stands for in a list of `want`: itself, or what a
    /// `stmts` or `decls` node holds spliced in.
    fn items(&mut self, c: &Node, want: Want, out: &mut Vec<syntax::Node>) {
        let splices = (c.kind == Kind::Stmts && want.holds_stmts())
            || (c.kind == Kind::Decls && want.holds_members());
        if splices {
            for x in &c.children {
                self.items(x, want, out);
            }
            return;
        }
        if c.kind == Kind::Absent && want.holds_members() {
            return;
        }
        if let Some(x) = self.take(c, want) {
            out.push(x);
        }
    }

    pub(crate) fn expr(&mut self, n: &Node) -> Expr {
        match self.take(n, Want::expr()) {
            Some(x) => lift::expr(&x),
            None => Expr {
                kind: crate::pipeline::ast::ExprKind::Error,
                span: self.use_span,
            },
        }
    }

    /// Statements, with any `stmts` node among them spliced in.
    pub(crate) fn stmts(&mut self, ns: &[Node]) -> Vec<Stmt> {
        let mut out = Vec::new();
        for n in ns {
            self.items(n, Want::stmt(), &mut out);
        }
        out.iter().map(lift::stmt).collect()
    }

    /// Declarations: one, or the declarations of a `decls` node. Fields
    /// and constants are only for a record's members.
    pub(crate) fn decls(&mut self, n: &Node) -> Vec<Decl> {
        let mut out = Vec::new();
        self.items(n, Want::member(), &mut out);
        let mut decls = Vec::new();
        for m in &out {
            if m.kind.is_decl() || m.kind == Kind::Hole {
                decls.push(lift::decl(m));
            } else {
                self.diags.push(Diagnostic::error(
                    m.span,
                    format!(
                        "macro `{}` made a `{}` node where a declaration goes",
                        self.expansion.macro_name, m.kind
                    ),
                ));
            }
        }
        decls
    }

    pub(crate) fn decl(&mut self, n: &Node) -> Option<Decl> {
        self.decls(n).into_iter().next()
    }
}

/// A name or `Model[X]` from an expression quote, as the type it spells.
fn expr_as_type(n: &Node) -> Option<Node> {
    let named = |base: &Node, args: Vec<Node>| {
        let name = Node::leaf(Kind::Name, &base.text, base.at);
        Node::new(
            Kind::TName,
            "",
            std::iter::once(name).chain(args).collect(),
            n.at,
        )
    };
    match n.kind {
        Kind::Name => Some(named(n, Vec::new())),
        Kind::Index => {
            let [base, index] = &n.children[..] else {
                return None;
            };
            if base.kind != Kind::Name {
                return None;
            }
            let args = if index.kind == Kind::Tuple {
                index.children.clone()
            } else {
                vec![index.clone()]
            };
            Some(named(base, args))
        }
        _ => None,
    }
}
