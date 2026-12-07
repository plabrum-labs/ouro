//! The `Syntax` nodes macros take and return, `quote:` filling, and the
//! line protocol a macro library program speaks (`docs/architecture.md`,
//! "Macros").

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
    /// A derive's defs become methods and keep their names.
    static KEEP_TOP: Cell<bool> = const { Cell::new(false) };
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

/// Fill a quote's template: rename what it binds, then put the holes in.
pub fn fill(template: Node, holes: Vec<Hole>) -> Node {
    let mut t = template;
    let mut h = Hygiene::default();
    h.open(true);
    let top: Vec<&mut Node> = if t.kind == "decls" {
        t.children.iter_mut().collect()
    } else {
        vec![&mut t]
    };
    for d in top {
        if matches!(d.kind.as_str(), "def" | "value") && !KEEP_TOP.with(|k| k.get()) {
            d.text = h.bind(&d.text);
        }
    }
    h.walk(&mut t);
    put_holes(t, &holes)
        .pop()
        .unwrap_or_else(|| Node::leaf("absent", "", -1))
}

/// Renames what a quote binds, each within its scope, so a quote can't
/// capture or shadow the user's names. A local's scope runs from its
/// binding to the end of its function; a comprehension's, lambda's, `case`'s,
/// `with`'s and `except`'s names are theirs alone. Parameters of the
/// declarations a quote makes keep their names: callers pass them by name.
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

/// `n` with its holes filled: one node, or (for a spliced hole) several.
fn put_holes(n: Node, holes: &[Hole]) -> Vec<Node> {
    if n.kind == "hole" || n.kind == "t_hole" {
        let at = n.at;
        if n.kind == "t_hole" {
            let one = |v: &Node| as_type(placed(v.clone(), at));
            return match n.text.parse::<usize>().ok().and_then(|i| holes.get(i)) {
                Some(Hole::One(v)) => vec![one(v)],
                Some(Hole::Many(vs)) => vs.iter().map(one).collect(),
                None => Vec::new(),
            };
        }
        return match n.text.parse::<usize>().ok().and_then(|i| holes.get(i)) {
            Some(Hole::One(v)) => vec![placed(v.clone(), at)],
            Some(Hole::Many(vs)) => vs.iter().map(|v| placed(v.clone(), at)).collect(),
            None => Vec::new(),
        };
    }
    if n.kind == "arg" && n.text.is_empty() && n.children.len() == 1 && n.children[0].kind == "hole"
    {
        let at = n.at;
        let Node { mut children, .. } = n;
        let filled = put_holes(children.remove(0), holes);
        return filled
            .into_iter()
            .map(|v| {
                if v.kind == "arg" {
                    v
                } else {
                    Node::new("arg", "", vec![v], at)
                }
            })
            .collect();
    }
    // A hole on its own line is in a statement's place.
    if n.kind == "expr_stmt" && n.children.len() == 1 && n.children[0].kind == "hole" {
        let at = n.at;
        let Node { mut children, .. } = n;
        let filled = put_holes(children.remove(0), holes);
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
            if let Some(Hole::One(v)) = holes.get(i) {
                n.text = v.text.clone();
            }
        }
    }
    let children = std::mem::take(&mut n.children);
    for c in children {
        let filled = put_holes(c, holes);
        for v in filled {
            // A spliced list of declarations goes into the list it is in.
            if v.kind == "decls" && n.kind == "decls" {
                n.children.extend(v.children);
            } else {
                n.children.push(v);
            }
        }
    }
    vec![n]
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

/// Run `run` with `host` answering `definition`, and `derive` set as a served derive's flag is.
pub fn with_host<R>(
    host: &mut dyn FnMut(Node) -> Node,
    derive: bool,
    run: impl FnOnce() -> R,
) -> R {
    let boxed: Box<dyn FnMut(Node) -> Node + '_> = Box::new(host);
    // The host is removed again before `with_host` returns, so it never outlives `host`.
    let boxed: Host = unsafe { std::mem::transmute(boxed) };
    HOST.with(|h| *h.borrow_mut() = Some(boxed));
    KEEP_TOP.with(|k| k.set(derive));
    let out = run();
    HOST.with(|h| *h.borrow_mut() = None);
    KEEP_TOP.with(|k| k.set(false));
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
        let derive = use_node
            .children
            .get(13)
            .is_some_and(|f| f.kind == "form_head" && f.text == "derive");
        KEEP_TOP.with(|k| k.set(derive));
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
