//! The `Syntax` nodes macros take and return, `quote:` filling, and the
//! line protocol a macro library program speaks.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, Write};

use ouro_rt::json::{self, Value};

use crate::Kind;

/// `at >= 0`: the compiler's span number; `at < 0`: written in a macro's
/// `quote:` at byte offset `-at - 1` of the macro's file.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub text: String,
    pub children: Vec<Node>,
    pub at: i64,
}

impl Node {
    pub fn new(kind: Kind, text: &str, children: Vec<Node>, at: i64) -> Node {
        Node {
            kind,
            text: text.to_string(),
            children,
            at,
        }
    }

    pub fn leaf(kind: Kind, text: &str, at: i64) -> Node {
        Node::new(kind, text, Vec::new(), at)
    }

    /// `{"k":kind,"t":text,"c":[...],"a":at}` on one line.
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
        out.push_str("],\"a\":");
        out.push_str(&self.at.to_string());
        out.push('}');
    }

    pub fn from_json(text: &str) -> Result<Node, String> {
        let v = json::parse(text).map_err(|e| e.message())?;
        Node::from_value(&v)
    }

    fn from_value(v: &Value) -> Result<Node, String> {
        let Value::Object(fields) = v else {
            return Err("a syntax node must be an object".into());
        };
        let mut node = Node::leaf(Kind::Absent, "", 0);
        for (k, v) in fields {
            match (k.as_str(), v) {
                ("k", Value::String(s)) => {
                    node.kind = Kind::from_name(s).ok_or_else(|| format!("no node kind `{s}`"))?;
                }
                ("t", Value::String(s)) => node.text = s.clone(),
                ("a", Value::Number(n)) => {
                    node.at = n.parse().map_err(|_| format!("bad position `{n}`"))?;
                }
                ("c", Value::Array(items)) => {
                    node.children = items
                        .iter()
                        .map(Node::from_value)
                        .collect::<Result<_, _>>()?;
                }
                _ => return Err(format!("unexpected field `{k}` in a syntax node")),
            }
        }
        Ok(node)
    }
}

// ----- quotes ------------------------------------------------------------------

/// The value put into a hole: `{x}` or `{..xs}`.
pub enum Hole {
    One(Node),
    Many(Vec<Node>),
}

type Host = Box<dyn FnMut(Node) -> Node>;

/// The `at` of a plain value (a `str`, `int` or `bool`) put in a hole: it
/// takes the hole's place.
pub const PLAIN: i64 = i64::MIN;

/// The `at` of a node a macro built for the user's module: its names mean
/// what they mean at the use, and it stands at the use.
pub const USER: i64 = i64::MIN + 1;

/// The kind of a `str` put in a hole: a name where a name goes, else a
/// string literal.
pub const PLAIN_STR: Kind = Kind::PlainStr;

thread_local! {
    static COUNTER: Cell<i64> = const { Cell::new(1) };
    /// What macros added to compile-time lists during this call.
    static COLLECTED: RefCell<Vec<(Node, Node)>> = const { RefCell::new(Vec::new()) };
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

pub fn set_counter(n: i64) {
    COUNTER.with(|c| c.set(n));
}

pub fn counter() -> i64 {
    COUNTER.with(|c| c.get())
}

/// Statements: a hole in a statement's place takes them as they are, and
/// wraps anything else as an expression statement.
pub const STATEMENT_KINDS: &[Kind] = &[
    Kind::Let,
    Kind::Return,
    Kind::If,
    Kind::Pass,
    Kind::ExprStmt,
    Kind::Raise,
    Kind::Try,
    Kind::Match,
    Kind::Yield,
    Kind::With,
    Kind::StmtError,
];

/// Fill a quote's template: rename the locals it binds, then put the holes
/// in. Names a quote declares at the top level or as members keep their
/// names. A hole of the wrong kind gives an `error` node at the hole.
pub fn fill(template: Node, holes: Vec<Hole>) -> Node {
    let mut t = template;
    let mut h = Hygiene::default();
    h.open(true);
    h.walk(&mut t);
    let mut filler = Filler {
        holes: &holes,
        problem: None,
    };
    let filled = filler.put(t).pop();
    filler
        .problem
        .or(filled)
        .unwrap_or_else(|| Node::leaf(Kind::Absent, "", -1))
}

/// Renames what a quote binds, each within its scope, so a quote can't
/// capture or shadow the user's names. A local's scope runs from its
/// binding to the end of its function; a comprehension's, lambda's, `case`'s,
/// `with`'s and `except`'s names are theirs alone. Parameters keep their
/// names: callers pass them by name.
#[derive(Default)]
struct Hygiene {
    /// Innermost last: whether it is a function's scope, and each name's
    /// new name (`None`: not renamed, as a parameter).
    scopes: Vec<(bool, HashMap<String, Option<String>>)>,
}

fn renamable(name: &str) -> bool {
    !name.is_empty() && name != "_" && name != "self" && !is_hole(name)
}

impl Hygiene {
    fn open(&mut self, function: bool) {
        self.scopes.push((function, HashMap::new()));
    }

    fn close(&mut self) {
        self.scopes.pop();
    }

    fn lookup(&self, name: &str) -> Option<&Option<String>> {
        self.scopes.iter().rev().find_map(|(_, s)| s.get(name))
    }

    /// Bind `name` in the innermost scope; its new name.
    fn bind(&mut self, name: &str) -> String {
        if !renamable(name) {
            return name.to_string();
        }
        let k = counter();
        set_counter(k + 1);
        let new = format!("{name}__{k}");
        if let Some((_, s)) = self.scopes.last_mut() {
            s.insert(name.to_string(), Some(new.clone()));
        }
        new
    }

    /// Bind local `name` in its function: a second binding of the same name
    /// there is the same local.
    fn bind_local(&mut self, name: &str) -> String {
        if !renamable(name) {
            return name.to_string();
        }
        let Some(i) = self.scopes.iter().rposition(|(f, _)| *f) else {
            return name.to_string();
        };
        if let Some(Some(new)) = self.scopes[i].1.get(name) {
            return new.clone();
        }
        let k = counter();
        set_counter(k + 1);
        let new = format!("{name}__{k}");
        self.scopes[i].1.insert(name.to_string(), Some(new.clone()));
        new
    }

    fn keep(&mut self, name: &str) {
        if let Some((_, s)) = self.scopes.last_mut() {
            s.insert(name.to_string(), None);
        }
    }

    fn walk_all(&mut self, nodes: &mut [Node]) {
        for c in nodes {
            self.walk(c);
        }
    }

    /// Bind the names of a target (`x`, `_`, `a, b`) with `bind`.
    fn bind_target(&mut self, t: &mut Node, local: bool) {
        match t.kind {
            Kind::Name => {
                t.text = if local {
                    self.bind_local(&t.text)
                } else {
                    self.bind(&t.text)
                };
            }
            _ => {
                for c in &mut t.children {
                    self.bind_target(c, local);
                }
            }
        }
    }

    fn bind_name(&mut self, n: &mut Node) {
        if n.kind == Kind::Name {
            n.text = self.bind(&n.text);
        }
    }

    fn walk(&mut self, n: &mut Node) {
        let k = &mut n.children;
        match n.kind {
            Kind::Name => {
                if let Some(Some(new)) = self.lookup(&n.text) {
                    n.text = new.clone();
                }
            }
            Kind::Let if k.len() == 4 => {
                self.walk_all(&mut k[1..]);
                self.bind_target(&mut k[0], true);
            }
            Kind::Yield if k.len() == 3 => {
                self.walk(&mut k[2]);
                self.bind_target(&mut k[1], true);
            }
            Kind::With if k.len() == 4 => {
                self.walk(&mut k[1]);
                self.open(false);
                self.bind_target(&mut k[2], false);
                self.walk(&mut k[3]);
                self.close();
            }
            Kind::Except if k.len() == 2 => {
                self.open(false);
                self.bind_name(&mut k[0]);
                self.walk(&mut k[1]);
                self.close();
            }
            Kind::Case | Kind::ExceptArm => {
                self.open(false);
                self.walk_all(k);
                self.close();
            }
            Kind::PBind if k.len() == 1 => self.bind_name(&mut k[0]),
            Kind::PAs if k.len() == 2 => {
                self.bind_name(&mut k[1]);
                self.walk(&mut k[0]);
            }
            Kind::Comp | Kind::DictComp if !k.is_empty() => {
                self.open(false);
                let (elem, clauses) = k.split_at_mut(1);
                for c in clauses {
                    if c.kind == Kind::CompFor && c.children.len() == 2 {
                        self.walk(&mut c.children[1]);
                        self.bind_target(&mut c.children[0], false);
                    } else {
                        self.walk(c);
                    }
                }
                self.walk_all(elem);
                self.close();
            }
            Kind::Lambda if k.len() == 4 => {
                self.open(true);
                for p in &mut k[1].children {
                    if p.kind == Kind::Param && p.children.len() == 3 {
                        self.walk_all(&mut p.children[1..]);
                        self.bind_name(&mut p.children[0]);
                    }
                }
                self.walk_all(&mut k[2..]);
                self.close();
            }
            Kind::Def => {
                self.open(true);
                self.keep("self");
                let params = view_slot(n, "params").map(|p| p.children.clone());
                for p in params.unwrap_or_default() {
                    if let Some(name) = p.children.first().filter(|_| p.kind == Kind::Param) {
                        self.keep(&name.text);
                    }
                }
                self.walk_parts(n);
                self.close();
            }
            _ => self.walk_parts(n),
        }
    }

    /// Walk a node's parts; a name in a slot that isn't an expression's
    /// (a field's, an attribute's, a declaration's) is not a use.
    fn walk_parts(&mut self, n: &mut Node) {
        let layout = n.kind.info().layout(n.children.len());
        for (i, c) in n.children.iter_mut().enumerate() {
            let in_expr = layout.as_ref().is_none_or(|l| (l[i].accepts)(Kind::Call));
            if c.kind != Kind::Name || in_expr {
                self.walk(c);
            }
        }
    }
}

/// The child in slot `name` of `n`, if `n` has that slot.
fn view_slot<'a>(n: &'a Node, name: &str) -> Option<&'a Node> {
    let layout = n.kind.info().layout(n.children.len())?;
    let i = layout.iter().position(|s| s.name == name)?;
    n.children.get(i)
}

fn is_hole(text: &str) -> bool {
    hole_index(text).is_some()
}

fn hole_index(text: &str) -> Option<usize> {
    text.strip_prefix('{')?.strip_suffix('}')?.parse().ok()
}

/// A plain value as code where the hole at `at` was.
fn placed(mut v: Node, at: i64) -> Node {
    if v.kind == PLAIN_STR {
        v.kind = Kind::Str;
    }
    if v.at == PLAIN {
        v.at = at;
    }
    v
}

/// A value put in a type's place: a `str` names a type, a name is one.
fn as_type(v: Node) -> Node {
    match v.kind {
        Kind::Str | Kind::Name => {
            let name = Node::leaf(Kind::Name, &v.text, v.at);
            Node::new(Kind::TName, "", vec![name], v.at)
        }
        _ => v,
    }
}

/// The name a value stands for in a name's place: a name or a string, or
/// the name of a declaration, field or parameter.
fn name_text(v: &Node) -> Option<&str> {
    let v = match (v.kind, &v.children[..]) {
        (Kind::Blame, [inner, _]) => inner,
        _ => v,
    };
    match v.kind {
        Kind::Name | Kind::Str | Kind::PlainStr => Some(&v.text),
        _ => view_slot(v, "name")
            .filter(|n| n.kind == Kind::Name)
            .map(|n| n.text.as_str()),
    }
}

/// The `arg` a `param` or a `let` line of a use stands for in a call:
/// `name=value`.
fn keyword_arg(v: &Node) -> Option<Node> {
    let (name, value) = match v.kind {
        Kind::Param => (view_slot(v, "name")?, view_slot(v, "default")?),
        Kind::Let => (view_slot(v, "target")?, view_slot(v, "value")?),
        _ => return None,
    };
    (name.kind == Kind::Name && value.kind != Kind::Absent)
        .then(|| Node::new(Kind::Arg, "", vec![name.clone(), value.clone()], v.at))
}

struct Filler<'a> {
    holes: &'a [Hole],
    /// The first hole of the wrong kind.
    problem: Option<Node>,
}

impl Filler<'_> {
    fn hole(&self, text: &str) -> Option<&Hole> {
        text.parse::<usize>().ok().and_then(|i| self.holes.get(i))
    }

    fn wrong(&mut self, at: i64, message: String) {
        if self.problem.is_none() {
            self.problem = Some(Node::new(
                Kind::Error,
                &message,
                vec![Node::leaf(Kind::Absent, "", at)],
                at,
            ));
        }
    }

    /// `n` with its holes filled: one node, or (for a spliced hole) several.
    fn put(&mut self, n: Node) -> Vec<Node> {
        if n.kind == Kind::Hole || n.kind == Kind::THole {
            let at = n.at;
            let as_one = |v: &Node| {
                let v = placed(v.clone(), at);
                if n.kind == Kind::THole {
                    as_type(v)
                } else {
                    v
                }
            };
            return match self.hole(&n.text) {
                Some(Hole::One(v)) => vec![as_one(v)],
                Some(Hole::Many(vs)) => vs.iter().map(as_one).collect(),
                None => Vec::new(),
            };
        }
        if n.kind == Kind::Arg
            && n.children.len() == 2
            && n.children[0].kind == Kind::Absent
            && n.children[1].kind == Kind::Hole
        {
            let at = n.at;
            let Node { mut children, .. } = n;
            let filled = self.put(children.remove(1));
            let mut out = Vec::new();
            for v in filled {
                if v.kind == Kind::Arg {
                    out.push(v);
                } else if let Some(arg) = keyword_arg(&v) {
                    out.push(arg);
                } else if v.kind == Kind::Param || v.kind == Kind::Let {
                    self.wrong(
                        at,
                        format!(
                            "`{}` has no value, so it can't be a keyword argument",
                            name_text(&v).unwrap_or("")
                        ),
                    );
                } else {
                    out.push(Node::new(
                        Kind::Arg,
                        "",
                        vec![Node::leaf(Kind::Absent, "", at), v],
                        at,
                    ));
                }
            }
            return out;
        }
        // A hole on its own line is in a statement's place.
        if n.kind == Kind::ExprStmt && n.children.len() == 1 && n.children[0].kind == Kind::Hole {
            let at = n.at;
            let Node { mut children, .. } = n;
            let filled = self.put(children.remove(0));
            let mut out = Vec::new();
            for v in filled {
                if v.kind == Kind::Stmts {
                    out.extend(v.children);
                } else if STATEMENT_KINDS.contains(&v.kind) {
                    out.push(v);
                } else {
                    out.push(Node::new(Kind::ExprStmt, "", vec![v], at));
                }
            }
            return out;
        }
        let mut n = n;
        if n.kind != Kind::Str && n.kind != Kind::FstrLit {
            if let Some(i) = hole_index(&n.text) {
                match self.holes.get(i) {
                    Some(Hole::One(v)) => match name_text(v) {
                        Some(t) => n.text = t.to_string(),
                        None => self.wrong(
                            n.at,
                            format!("a name goes here, and this hole is a `{}` node", v.kind),
                        ),
                    },
                    _ => self.wrong(n.at, "a name goes here, and this hole is a list".into()),
                }
            }
        }
        let children = std::mem::take(&mut n.children);
        for c in children {
            for v in self.put(c) {
                // A spliced list of declarations goes into the list it is in.
                if v.kind == Kind::Decls && (n.kind == Kind::Decls || n.kind == Kind::Members) {
                    n.children.extend(v.children);
                } else {
                    n.children.push(v);
                }
            }
        }
        vec![n]
    }
}

// ----- talking to the compiler ---------------------------------------------------

/// `definition(name)`: the code of the declaration `name` names, from the
/// compiler.
pub fn definition(name: Node) -> Node {
    let host = HOST.with(|h| h.borrow_mut().take());
    match host {
        Some(mut f) => {
            let out = f(name);
            HOST.with(|h| *h.borrow_mut() = Some(f));
            out
        }
        None => {
            let at = name.at;
            Node::new(
                Kind::Error,
                "`definition` isn't available to the built-in macros",
                vec![name],
                at,
            )
        }
    }
}

/// Run `run` with `host` answering `definition`.
pub fn with_host<R>(host: &mut dyn FnMut(Node) -> Node, run: impl FnOnce() -> R) -> R {
    let boxed: Box<dyn FnMut(Node) -> Node + '_> = Box::new(host);
    // The host is removed again before `with_host` returns, so it never outlives `host`.
    let boxed: Host = unsafe { std::mem::transmute(boxed) };
    HOST.with(|h| *h.borrow_mut() = Some(boxed));
    let out = run();
    HOST.with(|h| *h.borrow_mut() = None);
    out
}

/// `collect(target, item)`: add `item` to the compile-time list of `target`.
pub fn collect(target: Node, item: Node) {
    let item = placed(item, target.at);
    COLLECTED.with(|c| c.borrow_mut().push((target, item)));
}

/// A new local name `name__k` for the user's module, numbered like quote renames.
pub fn fresh(name: &str) -> Node {
    let k = counter();
    set_counter(k + 1);
    Node::leaf(Kind::Name, &format!("{name}__{k}"), USER)
}

/// What `collect` gathered since the last call, oldest first.
pub fn take_collected() -> Vec<(Node, Node)> {
    COLLECTED.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// The main loop of a macro library program: read `expand` requests from
/// stdin, run the macro, write the `result`. `expand` runs macro `name` on
/// a use, or says there is no such macro.
pub fn serve(expand: fn(&str, Node) -> Option<Node>) {
    ouro_rt::reserve_stdout();
    HOST.with(|h| {
        *h.borrow_mut() = Some(Box::new(|name: Node| {
            send(&Node::new(Kind::Definition, "", vec![name], 0));
            match read_line() {
                Some(n) => n,
                None => std::process::exit(ouro_rt::TRAP_EXIT_CODE),
            }
        }))
    });
    while let Some(req) = read_line() {
        if req.kind != Kind::Expand || req.children.len() != 1 {
            continue;
        }
        set_counter(req.at);
        let use_node = req.children.into_iter().next().expect("one child");
        let out = expand(&req.text, use_node).unwrap_or_else(|| {
            Node::leaf(Kind::Error, &format!("no macro named `{}`", req.text), 0)
        });
        let collected = take_collected()
            .into_iter()
            .map(|(t, i)| Node::new(Kind::Pair, "", vec![t, i], 0))
            .collect();
        send(&Node::new(
            Kind::Reply,
            "",
            vec![out, Node::new(Kind::Collected, "", collected, 0)],
            counter(),
        ));
    }
}

fn send(n: &Node) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", n.to_json());
    let _ = out.flush();
}

fn read_line() -> Option<Node> {
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Node::from_json(line.trim_end()).ok(),
    }
}
