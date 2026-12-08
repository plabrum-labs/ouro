//! The `Syntax` nodes macros take and return, `quote:` filling, and the
//! line protocol a macro library program speaks.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, Write};

use crate::json::{self, Value};

/// `at >= 0`: the compiler's span number; `at < 0`: written in a macro's
/// `quote:` at byte offset `-at - 1` of the macro's file.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: String,
    pub text: String,
    pub children: Vec<Node>,
    pub at: i64,
}

impl Node {
    pub fn new(kind: &str, text: &str, children: Vec<Node>, at: i64) -> Node {
        Node {
            kind: kind.to_string(),
            text: text.to_string(),
            children,
            at,
        }
    }

    pub fn leaf(kind: &str, text: &str, at: i64) -> Node {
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
        json::write_str(out, &self.kind);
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
        let mut node = Node::leaf("", "", 0);
        for (k, v) in fields {
            match (k.as_str(), v) {
                ("k", Value::String(s)) => node.kind = s.clone(),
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
pub const PLAIN_STR: &str = "$str";

static SERVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// While a macro library serves the compiler, stdout carries the protocol,
/// so `print` writes to stderr.
pub fn serving() -> bool {
    SERVING.load(std::sync::atomic::Ordering::Relaxed)
}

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
pub const STATEMENT_KINDS: &[&str] = &[
    "let",
    "return",
    "if",
    "pass",
    "expr_stmt",
    "raise",
    "try",
    "match",
    "yield",
    "with",
    "stmt_error",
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
        .unwrap_or_else(|| Node::leaf("absent", "", -1))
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

    fn walk(&mut self, n: &mut Node) {
        match n.kind.as_str() {
            "name" => {
                if let Some(Some(new)) = self.lookup(&n.text) {
                    n.text = new.clone();
                }
            }
            "let" | "yield" => {
                self.walk_all(&mut n.children);
                n.text = self.bind_local(&n.text);
            }
            "with" => {
                let first = 1.min(n.children.len());
                let (call, rest) = n.children.split_at_mut(first);
                self.walk_all(call);
                self.open(false);
                n.text = self.bind(&n.text);
                self.walk_all(rest);
                self.close();
            }
            "except" | "case" | "except_arm" => {
                self.open(false);
                n.text = self.bind(&n.text);
                self.walk_all(&mut n.children);
                self.close();
            }
            "p_bind" | "p_as" => {
                n.text = self.bind(&n.text);
                self.walk_all(&mut n.children);
            }
            "comp" => {
                self.open(false);
                let first = 1.min(n.children.len());
                let (elem, clauses) = n.children.split_at_mut(first);
                for c in clauses {
                    self.walk_all(&mut c.children);
                    if c.kind == "comp_for" {
                        c.text = self.bind(&c.text);
                    }
                }
                self.walk_all(elem);
                self.close();
            }
            "lambda" => {
                self.open(true);
                if let Some(params) = n.children.first_mut() {
                    for p in &mut params.children {
                        self.walk_all(&mut p.children);
                        p.text = self.bind(&p.text);
                    }
                }
                let rest = n.children.get_mut(1..).unwrap_or_default();
                self.walk_all(rest);
                self.close();
            }
            "def" => {
                self.open(true);
                self.keep("self");
                if let Some(params) = n.children.get(2) {
                    let names: Vec<String> =
                        params.children.iter().map(|p| p.text.clone()).collect();
                    for name in names {
                        self.keep(&name);
                    }
                }
                self.walk_all(&mut n.children);
                self.close();
            }
            _ => self.walk_all(&mut n.children),
        }
    }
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
        v.kind = "str".into();
    }
    if v.at == PLAIN {
        v.at = at;
    }
    v
}

/// A value put in a type's place: a `str` names a type, a name is one.
fn as_type(v: Node) -> Node {
    match v.kind.as_str() {
        "str" | "name" => Node::new("t_name", &v.text, Vec::new(), v.at),
        _ => v,
    }
}

/// Kinds whose text is a name, so they can stand in a name's place.
const NAMED: &[&str] = &[
    "name", "str", "t_name", "param", "field", "def", "record", "enum", "property", "variant",
    "value", "type", "contract", "module",
];

/// The `arg` a `param` or a `let` line of a use stands for in a call:
/// `name=value`.
fn keyword_arg(v: &Node) -> Option<Node> {
    let value = match v.kind.as_str() {
        "param" => v.children.get(1),
        "let" => v.children.get(1),
        _ => None,
    }?;
    (value.kind != "absent").then(|| Node::new("arg", &v.text, vec![value.clone()], v.at))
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
                "error",
                &message,
                vec![Node::leaf("absent", "", at)],
                at,
            ));
        }
    }

    /// `n` with its holes filled: one node, or (for a spliced hole) several.
    fn put(&mut self, n: Node) -> Vec<Node> {
        if n.kind == "hole" || n.kind == "t_hole" {
            let at = n.at;
            let as_one = |v: &Node| {
                let v = placed(v.clone(), at);
                if n.kind == "t_hole" {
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
        if n.kind == "arg"
            && n.text.is_empty()
            && n.children.len() == 1
            && n.children[0].kind == "hole"
        {
            let at = n.at;
            let Node { mut children, .. } = n;
            let filled = self.put(children.remove(0));
            let mut out = Vec::new();
            for v in filled {
                if v.kind == "arg" {
                    out.push(v);
                } else if let Some(arg) = keyword_arg(&v) {
                    out.push(arg);
                } else if v.kind == "param" || v.kind == "let" {
                    self.wrong(
                        at,
                        format!(
                            "`{}` has no value, so it can't be a keyword argument",
                            v.text
                        ),
                    );
                } else {
                    out.push(Node::new("arg", "", vec![v], at));
                }
            }
            return out;
        }
        // A hole on its own line is in a statement's place.
        if n.kind == "expr_stmt" && n.children.len() == 1 && n.children[0].kind == "hole" {
            let at = n.at;
            let Node { mut children, .. } = n;
            let filled = self.put(children.remove(0));
            let mut out = Vec::new();
            for v in filled {
                if v.kind == "stmts" {
                    out.extend(v.children);
                } else if STATEMENT_KINDS.contains(&v.kind.as_str()) {
                    out.push(v);
                } else {
                    out.push(Node::new("expr_stmt", "", vec![v], at));
                }
            }
            return out;
        }
        let mut n = n;
        if n.kind != "str" && n.kind != "fstr_lit" {
            if let Some(i) = hole_index(&n.text) {
                match self.holes.get(i) {
                    Some(Hole::One(v))
                        if NAMED.contains(&v.kind.as_str()) || v.kind == PLAIN_STR =>
                    {
                        n.text = v.text.clone();
                    }
                    Some(Hole::One(v)) => self.wrong(
                        n.at,
                        format!("a name goes here, and this hole is a `{}` node", v.kind),
                    ),
                    _ => self.wrong(n.at, "a name goes here, and this hole is a list".into()),
                }
            }
        }
        let children = std::mem::take(&mut n.children);
        for c in children {
            for v in self.put(c) {
                // A spliced list of declarations goes into the list it is in.
                if v.kind == "decls" && (n.kind == "decls" || n.kind == "members") {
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
                "error",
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

/// What `collect` gathered since the last call, oldest first.
pub fn take_collected() -> Vec<(Node, Node)> {
    COLLECTED.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// The main loop of a macro library program: read `expand` requests from
/// stdin, run the macro, write the `result`. `expand` runs macro `name` on
/// a use, or says there is no such macro.
pub fn serve(expand: fn(&str, Node) -> Option<Node>) {
    SERVING.store(true, std::sync::atomic::Ordering::Relaxed);
    HOST.with(|h| {
        *h.borrow_mut() = Some(Box::new(|name: Node| {
            send(&Node::new("definition", "", vec![name], 0));
            match read_line() {
                Some(n) => n,
                None => std::process::exit(crate::TRAP_EXIT_CODE),
            }
        }))
    });
    while let Some(req) = read_line() {
        if req.kind != "expand" || req.children.len() != 1 {
            continue;
        }
        set_counter(req.at);
        let use_node = req.children.into_iter().next().expect("one child");
        let out = expand(&req.text, use_node)
            .unwrap_or_else(|| Node::leaf("error", &format!("no macro named `{}`", req.text), 0));
        let collected = take_collected()
            .into_iter()
            .map(|(t, i)| Node::new("pair", "", vec![t, i], 0))
            .collect();
        send(&Node::new(
            "result",
            "",
            vec![out, Node::new("collected", "", collected, 0)],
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
