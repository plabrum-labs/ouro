//! `ouro_syntax`: the syntax tree the compiler and macros share, and the
//! protocol a macro library program speaks ([`macros`]). Its kinds are in
//! [`schema`]; a node of a kind always has that kind's slots, which the
//! typed views in [`view`] read. Only the compiler, the built-in macros and
//! macro library programs link it.

pub mod macros;
mod schema;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use ouro_rt::json::{self, Value};

pub use schema::{view, Kind};

/// Identifies a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// A half-open byte range `start..end` in one file.
///
/// `mark` is 0 for code as written. A node a macro made (from a `quote:`)
/// or the compiler copied (a contract's default hook) gets a fresh nonzero
/// mark: it points at the text it came from, but is a different key in the
/// checker's span-keyed tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub file: FileId,
    pub start: usize,
    pub end: usize,
    pub mark: u32,
}

impl Span {
    pub fn new(file: FileId, start: usize, end: usize) -> Span {
        debug_assert!(start <= end);
        Span {
            file,
            start,
            end,
            mark: 0,
        }
    }

    pub fn marked(self, mark: u32) -> Span {
        Span { mark, ..self }
    }

    /// A zero-width span at `pos`.
    pub fn point(file: FileId, pos: usize) -> Span {
        Span::new(file, pos, pos)
    }

    /// The smallest span covering both `self` and `other`.
    pub fn to(self, other: Span) -> Span {
        debug_assert_eq!(self.file, other.file);
        Span::new(
            self.file,
            self.start.min(other.start),
            self.end.max(other.end),
        )
        .marked(self.mark)
    }

    /// A zero-width span at the end of `self`.
    pub fn end_point(self) -> Span {
        Span::point(self.file, self.end).marked(self.mark)
    }

    pub fn len(self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// A node: what kind it is, its text (a name, a literal's value, an
/// operator), its slots in order, and where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub text: Arc<str>,
    pub children: Arc<[Node]>,
    pub span: Span,
}

impl Node {
    pub fn new(kind: Kind, text: &str, children: Vec<Node>, span: Span) -> Node {
        Node {
            kind,
            text: Arc::from(text),
            children: children.into(),
            span,
        }
    }

    pub fn leaf(kind: Kind, text: &str, span: Span) -> Node {
        Node::new(kind, text, Vec::new(), span)
    }

    /// What fills an optional slot that is empty.
    pub fn absent(span: Span) -> Node {
        Node::leaf(Kind::Absent, "", span)
    }

    pub fn is_absent(&self) -> bool {
        self.kind == Kind::Absent
    }

    /// Where the slot `name` of this node's kind is among its children.
    /// Panics when the kind has no such slot.
    pub fn slot_range(&self, name: &str) -> std::ops::Range<usize> {
        let slots = self.kind.info().slots;
        let fixed = slots.iter().filter(|s| s.card != Card::Many).count();
        let items = self.children.len().saturating_sub(fixed);
        let mut at = 0;
        for s in slots {
            let len = if s.card == Card::Many { items } else { 1 };
            if s.name == name {
                return at..at + len;
            }
            at += len;
        }
        panic!("a `{}` node has no slot `{name}`", self.kind.name())
    }

    /// The child in the one-node slot `name` (absent when it is empty).
    pub fn part(&self, name: &str) -> &Node {
        &self.children[self.slot_range(name).start]
    }

    /// The child in the one-node slot `name`, to change; the children are
    /// copied first if they are shared.
    pub fn part_mut(&mut self, name: &str) -> &mut Node {
        let i = self.slot_range(name).start;
        &mut Arc::make_mut(&mut self.children)[i]
    }

    /// The children in the slot `name`.
    pub fn parts(&self, name: &str) -> &[Node] {
        &self.children[self.slot_range(name)]
    }

    /// The children in the slot `name`, to change.
    pub fn parts_mut(&mut self, name: &str) -> &mut [Node] {
        let r = self.slot_range(name);
        &mut Arc::make_mut(&mut self.children)[r]
    }

    /// Replace the children in the many-node slot `name`.
    pub fn set_parts(&mut self, name: &str, items: Vec<Node>) {
        let r = self.slot_range(name);
        let mut kids = self.children.to_vec();
        kids.splice(r, items);
        self.children = kids.into();
    }

    /// `{"k":kind,"t":text,"c":[...],"s":[file,start,end,mark]}` on one line.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        out.push_str("{\"k\":");
        json::write_str(out, self.kind.name());
        out.push_str(",\"t\":");
        json::write_str(out, &self.text);
        out.push_str(",\"c\":[");
        for (i, c) in self.children.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            c.write(out);
        }
        let s = self.span;
        out.push_str(&format!(
            "],\"s\":[{},{},{},{}]}}",
            s.file.0, s.start, s.end, s.mark
        ));
    }

    pub fn from_json(text: &str) -> Result<Node, String> {
        let v = json::parse(text).map_err(|e| e.message())?;
        Node::from_value(&v)
    }

    fn from_value(v: &Value) -> Result<Node, String> {
        let Value::Object(fields) = v else {
            return Err("a syntax node must be an object".into());
        };
        let mut kind = None;
        let mut text: Arc<str> = Arc::from("");
        let mut children = Vec::new();
        let mut span = None;
        for (k, v) in fields {
            match (k.as_str(), v) {
                ("k", Value::String(s)) => {
                    kind = Some(Kind::from_name(s).ok_or_else(|| format!("no node kind `{s}`"))?);
                }
                ("t", Value::String(s)) => text = Arc::from(s.as_str()),
                ("c", Value::Array(items)) => {
                    children = items
                        .iter()
                        .map(Node::from_value)
                        .collect::<Result<_, _>>()?;
                }
                ("s", Value::Array(parts)) => {
                    let n: Vec<u64> = parts
                        .iter()
                        .map(|p| match p {
                            Value::Number(n) => n.parse().map_err(|_| format!("bad span `{n}`")),
                            _ => Err("a span is four numbers".to_string()),
                        })
                        .collect::<Result<_, _>>()?;
                    let [file, start, end, mark] = n[..] else {
                        return Err("a span is four numbers".into());
                    };
                    span = Some(
                        Span::new(FileId(file as u32), start as usize, end as usize)
                            .marked(mark as u32),
                    );
                }
                _ => return Err(format!("unexpected field `{k}` in a syntax node")),
            }
        }
        let kind = kind.ok_or("a syntax node needs a kind")?;
        let span = span.ok_or("a syntax node needs a span")?;
        Ok(Node {
            kind,
            text,
            children: children.into(),
            span,
        })
    }
}

impl std::fmt::Display for view::Name<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

impl<'a> view::Target<'a> {
    /// The names this target binds, left to right.
    pub fn names(&self) -> Vec<view::Name<'a>> {
        match self {
            view::Target::Name(n) => vec![*n],
            view::Target::Discard(_) | view::Target::Hole(_) => Vec::new(),
            view::Target::Targets(ts) => ts.items().flat_map(|t| t.names()).collect(),
        }
    }
}

impl<'a> view::ParamItem<'a> {
    /// The parameter's name; `{i}` for a hole.
    pub fn name(&self) -> String {
        match self {
            view::ParamItem::Param(p) => p.name().text().to_string(),
            view::ParamItem::Hole(h) => format!("{{{}}}", h.text()),
        }
    }

    pub fn name_span(&self) -> Span {
        match self {
            view::ParamItem::Param(p) => p.name().span(),
            view::ParamItem::Hole(h) => h.span(),
        }
    }

    pub fn default(&self) -> Option<view::Expr<'a>> {
        match self {
            view::ParamItem::Param(p) => p.default(),
            view::ParamItem::Hole(_) => None,
        }
    }

    pub fn ty(&self) -> Option<view::TypeExpr<'a>> {
        match self {
            view::ParamItem::Param(p) => p.ty(),
            view::ParamItem::Hole(_) => None,
        }
    }
}

impl<'a> view::Decl<'a> {
    pub fn parts(&self) -> view::DeclParts<'a> {
        view::DeclParts(self.node())
    }
}

impl<'a> view::DeclParts<'a> {
    pub fn kind(&self) -> Kind {
        self.0.kind
    }

    /// The declaration's name; `{i}` for a hole.
    pub fn name_text(&self) -> String {
        match self.0.kind {
            Kind::Hole => format!("{{{}}}", self.0.text),
            _ => self.name().text().to_string(),
        }
    }

    pub fn name_span(&self) -> Span {
        match self.0.kind {
            Kind::Hole => self.0.span,
            _ => self.name().span(),
        }
    }

    /// The parameters, none when the declaration has no list.
    pub fn param_items(&self) -> impl Iterator<Item = view::ParamItem<'a>> + 'a {
        let ps = match self.0.kind {
            Kind::Hole => None,
            _ => self.params(),
        };
        ps.into_iter().flat_map(|p| p.items())
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A typed reading of a node: a kind's view, or a category's enum.
pub trait View<'a>: Sized {
    /// What the view holds, for messages: "an expression".
    const DESC: &'static str;
    /// The view of `n`, which must be a kind it accepts.
    fn of(n: &'a Node) -> Self;
    fn accepts(k: Kind) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card {
    One,
    Opt,
    /// Any number of children; a kind has at most one such slot.
    Many,
}

/// A slot of a kind: its name, how many children fill it, and which kinds.
#[derive(Clone, Copy)]
pub struct Slot {
    pub name: &'static str,
    pub card: Card,
    pub accepts: fn(Kind) -> bool,
    pub desc: &'static str,
}

/// A kind's entry in the schema.
pub struct KindInfo {
    pub kind: Kind,
    /// What the text holds; `None` when it is always empty.
    pub text: Option<&'static str>,
    pub slots: &'static [Slot],
}

impl KindInfo {
    /// The slot each child of a node with `len` children fills, or `None`
    /// when no number of children fits.
    pub fn layout(&self, len: usize) -> Option<Vec<&'static Slot>> {
        let fixed = self.slots.iter().filter(|s| s.card != Card::Many).count();
        match self.slots.iter().position(|s| s.card == Card::Many) {
            None => (len == fixed).then(|| self.slots.iter().collect()),
            Some(m) => {
                let items = len.checked_sub(fixed)?;
                let mut out: Vec<&Slot> = self.slots[..m].iter().collect();
                out.extend(std::iter::repeat_n(&self.slots[m], items));
                out.extend(self.slots[m + 1..].iter());
                Some(out)
            }
        }
    }
}

/// A node whose shape is not its kind's: `node` is where.
#[derive(Clone, Debug, PartialEq)]
pub struct Malformed {
    pub node: Node,
    pub message: String,
}

/// Check `n` and everything under it against the schema: each child is a
/// kind its slot takes, and an empty slot is `absent` only where the slot
/// is optional.
pub fn validate(n: &Node) -> Result<(), Malformed> {
    let info = n.kind.info();
    let bad = |message: String| {
        Err(Malformed {
            node: n.clone(),
            message,
        })
    };
    if info.text.is_none() && !n.text.is_empty() {
        return bad(format!("a `{}` node has no text", n.kind.name()));
    }
    let Some(layout) = info.layout(n.children.len()) else {
        let fixed = info.slots.iter().filter(|s| s.card != Card::Many).count();
        let many = info.slots.iter().any(|s| s.card == Card::Many);
        return bad(format!(
            "a `{}` node has {}{} part{}, not {}",
            n.kind.name(),
            if many { "at least " } else { "" },
            fixed,
            if fixed == 1 { "" } else { "s" },
            n.children.len()
        ));
    };
    for (c, slot) in n.children.iter().zip(layout) {
        let fits = (c.kind == Kind::Absent && slot.card == Card::Opt) || (slot.accepts)(c.kind);
        if !fits {
            return Err(Malformed {
                node: c.clone(),
                message: format!(
                    "a `{}` node where {} goes (the `{}` of a `{}`)",
                    c.kind.name(),
                    slot.desc,
                    slot.name,
                    n.kind.name()
                ),
            });
        }
        validate(c)?;
    }
    Ok(())
}
