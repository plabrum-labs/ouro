//! The macro boundary. Out: each node of the tree with its span replaced
//! by an `at` the macro hands back. Back: wire nodes → the syntax tree,
//! checked against the schema, with each `at` mapped back to a span.

use std::collections::{HashMap, HashSet};

use ouro_syntax::macros::Node;
use ouro_syntax::{self as syntax, view as v, Card, Kind, Slot};

use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};

/// Where each node came from, as the `at` the macro sees.
pub(crate) enum Origin {
    /// User code: `at` numbers the spans.
    User { spans: Vec<Span> },
    /// A quote's template, compiled into the macro: `at` is `-offset - 1`.
    Template,
}

pub(crate) struct Enc {
    pub origin: Origin,
    /// How many spans belong to the use itself; later ones are copied on the way back.
    pub own: usize,
}

impl Enc {
    pub(crate) fn user() -> Enc {
        Enc {
            origin: Origin::User { spans: Vec::new() },
            own: usize::MAX,
        }
    }

    pub(crate) fn template() -> Enc {
        Enc {
            origin: Origin::Template,
            own: usize::MAX,
        }
    }

    /// Everything sent so far is the use's; what comes later is a definition's.
    pub(crate) fn claim_own(&mut self) {
        if let (Origin::User { spans }, usize::MAX) = (&self.origin, self.own) {
            self.own = spans.len();
        }
    }

    /// The file a node sent to the macro was written in.
    pub(crate) fn file_of(&self, at: i64) -> Option<FileId> {
        match &self.origin {
            Origin::User { spans } => spans.get(usize::try_from(at).ok()?).map(|s| s.file),
            Origin::Template => None,
        }
    }

    fn at(&mut self, span: Span) -> i64 {
        match &mut self.origin {
            Origin::User { spans } => {
                spans.push(span);
                spans.len() as i64 - 1
            }
            Origin::Template => -(span.start as i64) - 1,
        }
    }

    /// The node as the macro sees it.
    pub(crate) fn wire(&mut self, n: &syntax::Node) -> Node {
        if n.kind == Kind::Absent {
            return Node::leaf(Kind::Absent, "", -1);
        }
        let at = self.at(n.span);
        let children = n.children.iter().map(|c| self.wire(c)).collect();
        Node::new(n.kind, &n.text, children, at)
    }

    /// The use of an operator or clause macro: `a and b`, `elif c: body`.
    pub(crate) fn clause_use(
        &mut self,
        name: &str,
        span: Span,
        args: Vec<syntax::Node>,
        body: Option<syntax::Node>,
        rest: Option<syntax::Node>,
    ) -> Node {
        let u = UseParts {
            args,
            body,
            rest,
            ..UseParts::default()
        };
        self.use_node(name, span, u)
    }

    /// The use of an expression macro: `name(args)` or `recv.name(args)`;
    /// keyword arguments are its settings.
    pub(crate) fn expr_use(
        &mut self,
        name: &str,
        span: Span,
        recv: Option<&syntax::Node>,
        args: &[syntax::Node],
    ) -> Node {
        let mut u = UseParts {
            on: recv.cloned(),
            ..UseParts::default()
        };
        for a in args.iter().map(v::Arg) {
            let value = a.value().node().clone();
            match a.name() {
                Some(n) => {
                    let span = value.span;
                    u.params
                        .push(v::Param::new(span, n.node().clone(), None, Some(value)));
                }
                None => u.args.push(value),
            }
        }
        self.use_node(name, span, u)
    }

    fn use_node(&mut self, name: &str, span: Span, u: UseParts) -> Node {
        let n = v::new_decl(
            Kind::Use,
            span,
            None,
            syntax::Node::leaf(Kind::Name, name, span),
            None,
            v::Tparams::new(span, Vec::new()),
            Some(v::Params::new(span, u.params)),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            u.body,
            v::Members::new(span, Vec::new()),
            v::Variants::new(span, Vec::new()),
            None,
            None,
            u.on,
            v::Args::new(span, u.args),
            u.rest,
            None,
            None,
            None,
        );
        self.wire(&n)
    }
}

#[derive(Default)]
struct UseParts {
    params: Vec<syntax::Node>,
    args: Vec<syntax::Node>,
    on: Option<syntax::Node>,
    body: Option<syntax::Node>,
    rest: Option<syntax::Node>,
}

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
    /// Inside `Syntax.blame`: errors here are reported at this span, with this note.
    pub blame: Option<(Span, String)>,
}

pub(crate) struct Dec<'a> {
    pub spans: &'a [Span],
    pub own: usize,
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
        let s = self.plain_span(at);
        let Some(blame) = self.expansion.blame.clone() else {
            return s;
        };
        let marked = self.fresh(s);
        let mut x = self
            .expansions
            .get(&s)
            .cloned()
            .unwrap_or_else(|| self.expansion.clone());
        x.blame = Some(blame);
        self.expansions.insert(marked, x);
        marked
    }

    fn plain_span(&mut self, at: i64) -> Span {
        if at == ouro_syntax::macros::USER {
            let s = self.fresh(self.use_span);
            let mut origin = self.expansion.clone();
            origin.at_use = Some(self.use_span);
            self.expansions.insert(s, origin);
            return s;
        }
        if at >= 0 && (at as usize) < self.spans.len() {
            let s = self.spans[at as usize];
            if (at as usize) < self.own && self.used.insert(at as usize) {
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
        if n.kind == Kind::Blame {
            return self.blamed(n, want);
        }
        if n.kind == Kind::Error {
            self.error_node(n);
            return None;
        }
        if want.holds_stmts() && <v::Expr as syntax::View>::accepts(n.kind) {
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

    /// `Syntax.blame(expr, at=node, note=...)`: `expr` as usual, its errors reported at `node`.
    fn blamed(&mut self, n: &Node, want: Want) -> Option<syntax::Node> {
        let [expr, at] = &n.children[..] else {
            self.bad(n, "a blame of an expression and a node");
            return None;
        };
        let target = match usize::try_from(at.at).ok().and_then(|i| self.spans.get(i)) {
            Some(s) => *s,
            None => self.plain_span(at.at),
        };
        let outer = self.expansion.blame.replace((target, n.text.clone()));
        let taken = self.take(expr, want);
        self.expansion.blame = outer;
        taken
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

    pub(crate) fn expr(&mut self, n: &Node) -> syntax::Node {
        self.take(n, Want::expr())
            .unwrap_or_else(|| syntax::Node::leaf(Kind::ErrorExpr, "", self.use_span))
    }

    /// Statements, with any `stmts` node among them spliced in.
    pub(crate) fn stmts(&mut self, ns: &[Node]) -> Vec<syntax::Node> {
        let mut out = Vec::new();
        for n in ns {
            self.items(n, Want::stmt(), &mut out);
        }
        out
    }

    /// Declarations: one, or the declarations of a `decls` node. Fields
    /// and constants are only for a record's members.
    pub(crate) fn decls(&mut self, n: &Node) -> Vec<syntax::Node> {
        let mut out = Vec::new();
        self.items(n, Want::member(), &mut out);
        let mut decls = Vec::new();
        for m in out {
            if m.kind.is_decl() || m.kind == Kind::Hole {
                decls.push(m);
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

    pub(crate) fn decl(&mut self, n: &Node) -> Option<syntax::Node> {
        self.decls(n).into_iter().next()
    }
}

/// A name, `Model[X]` or `X | None` from an expression quote, as the type it spells.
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
        Kind::NoneLit => Some(Node::leaf(Kind::TNone, "", n.at)),
        Kind::Binary => {
            let [lhs, op, rhs] = &n.children[..] else {
                return None;
            };
            if op.text != "|" {
                return None;
            }
            let members = vec![expr_as_type(lhs)?, expr_as_type(rhs)?];
            Some(Node::new(Kind::TUnion, "", members, n.at))
        }
        _ => None,
    }
}
