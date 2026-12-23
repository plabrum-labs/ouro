use ouro_syntax::Kind;
use std::collections::{HashMap, HashSet};

use ouro_syntax::macros::{fill, set_counter, Hole, Node};

use super::boundary::{Dec, Enc, Expansion, Origin};
use crate::driver::span::{FileId, Span};
use crate::pipeline::parser::parse;

#[test]
fn syntax_is_current() {
    let src = crate::driver::source::library::source("macros").expect("the macros module");
    let fresh = super::kinds::replace(src).expect("a section made from the schema");
    assert!(fresh == src, "macros.ouro is stale: run `just syntax`");
}

#[test]
fn builtins_are_current() {
    let current = include_str!("../../../../builtins/src/generated.rs");
    let fresh = super::builtins_rust().expect("the built-in macros compile");
    assert!(
        fresh == current,
        "crates/builtins/src/generated.rs is stale: run `just builtins`"
    );
}

/// A source that uses every construct, for tests that walk the whole tree.
const EVERY_CONSTRUCT: &str = r#"
record P implements Eq, Show:
    """A point."""
    private x: int
    tags: list[str] = []
        """Its tags."""

    def f(self, n: int) -> str | None raises ValueError:
        y = [a * 2 for a in [n, -n, *self.tags] if a > 0]
        d = {k: v for k, v in pairs}
        e = {"a": 1, "b": (2, 3)}
        match n:
            case 0 | 1 | -2 | 1.5 | "s" | True:
                return f"{self.x:>5} {y[0]} {z:,.2f} {w:08}"
            case Some(v=[first, *rest]) as s:
                pass
            case Pair(a, (b, _)) | Other() | None | [*_]:
                pass
            case _ if n > 2:
                pass
        with open_it() as h:
            raise ValueError(message="no") if n > 3 else None
        try:
            q = y[1:] + y[:2] + y[1:2]
        except Problem[int](code=c) if c > 1:
            raise
        except:
            pass
        r = lookup(n) except err:
            return None
        s, _ = (not ok, ~n)
        if a is None:
            pass
        elif b is not None:
            pass
        else:
            return (fn(q, t: int) -> int => q)("s")
        return None

    property size(self) -> int: ...

enum Shape[T: Eq] implements Eq:
    Circle(radius: int)
    Nothing()
    Empty

    def next(self) -> Shape[T]:
        return self

private type Handler = fn(int, name: str = ...) -> (int | None) lends raises E

LIMIT: int = 10
private RATE = 3

contract Greeter[T](derive=greet_derive):
    id: str

    def name(subject: T) -> str

    def greeting(subject: T) -> str:
        return Self.name(subject)

module Friendly implements Greeter[Person]:
    id = "friendly"

    def name(subject: Person) -> str:
        return subject.first

[T: Describe] T | None implements Describe:
    def describe(self) -> str:
        return "none"

extern def connect_at(path: str) -> Database

def opener(id: int) -> Conn lends:
    r = yield Conn(id=id)
    _ = yield r

def later[T](x: T) -> list[T]: ...

field_names point_fields on Point
screen home(path="home"):
    label = "Home"
action posts.delete(id: int) -> None raises E:
    pass

macro shapes(use: Use) -> Syntax:
    a = quote: {x} + f({..args}, k={v})
    b = quote: key={v}
    quote c:
        case Some(v):
            pass
    quote d:
        x = {y}
        {..rest}
        match x:
            {..arms}
            case {p}:
                pass
    quote e:
        {"limit"} = 3
        record {use.name} implements {..cs}:
            {"id"}: {t} = 0

            property {use.name}(self) -> {t}:
                return self.id

            {..ms}

            def f(self, {..ps}, {p}: int, k: int = 1) -> None:
                g({..kw}, {n}={v})
        record Id({base})
        {rec}
    return e
"#;

/// `{:#?}` of a node without where its spans are: decoding keeps the
/// shape exactly, but a node's span can be its parent's.
fn shape(s: String) -> String {
    s.lines()
        .filter(|l| {
            !["start: ", "end: ", "mark: "]
                .iter()
                .any(|p| l.trim_start().starts_with(p))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a macro hands back, received as the expand stage does.
fn receive<T>(spans: &[Span], use_span: Span, take: impl FnOnce(&mut Dec) -> T) -> T {
    let mut mark = 0;
    let mut expansions: HashMap<Span, Expansion> = HashMap::new();
    let mut dec = Dec {
        spans,
        own: usize::MAX,
        used: HashSet::new(),
        use_span,
        next_mark: &mut mark,
        expansions: &mut expansions,
        expansion: Expansion {
            macro_name: "test".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
            blame: None,
        },
        macro_src: None,
        diags: Vec::new(),
    };
    let back = take(&mut dec);
    assert!(dec.diags.is_empty(), "{:#?}", dec.diags);
    back
}

/// A declaration sent to a macro and received back is the same node,
/// except for where its spans are: a node's span can be its parent's.
#[test]
fn declarations_survive_a_trip_through_the_boundary() {
    let out = parse(FileId(0), EVERY_CONSTRUCT);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    for decl in &out.tree {
        let mut enc = Enc::user();
        let wire = enc.wire(decl);
        let node = Node::from_json(&wire.to_json()).expect("valid JSON");
        let Origin::User { spans, .. } = &enc.origin else {
            unreachable!()
        };
        let back = receive(spans, decl.span, |dec| dec.decl(&node)).expect("a declaration");
        assert_eq!(shape(format!("{back:#?}")), shape(format!("{decl:#?}")));
    }
}

#[test]
fn a_quote_with_a_block_is_a_statement() {
    let out = parse(
        FileId(0),
        "macro m(use: Use) -> Syntax:\n    return quote:\n        x = 1\n",
    );
    let messages: Vec<_> = out.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(
        messages,
        ["a quote with a block is a statement: write `quote name:` and the block, then use `name`"]
    );
}

#[test]
fn a_stub_a_macro_returns_keeps_its_ellipsis() {
    use crate::pipeline::tree::v;
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    quote q:\n        def later(x: int) -> int: ...\n    return q\n",
    );
    let filled = fill(t, Vec::new());
    let back = receive(&[], Span::new(FileId(0), 0, 0), |dec| dec.decls(&filled));
    let later = v::DeclParts(&back[0]);
    assert!(later.stub().is_some() && later.body().is_none());
}

#[test]
fn quotes_rename_what_they_bind() {
    set_counter(7);
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    quote q:\n        x = {v}\n        return x\n    return q\n",
    );
    let filled = fill(t, vec![Hole::One(Node::leaf(Kind::Name, "x", 3))]);
    // The hole is the user's `x`, which the quote's `x` doesn't capture.
    assert_eq!(
        shape_of(&filled),
        "stmts:(let:(name:x__7 absent: name:x absent:) return:(name:x__7))"
    );
    assert_eq!(filled.children[0].children[2].at, 3);
}

#[test]
fn hover_on_a_macro_use_shows_the_macro() {
    let main = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/constructs/macros/testdata/user_macros/main.ouro");
    let spec = crate::lsp::project::spec_for(&main);
    let mut map = crate::driver::span::SourceMap::new();
    let read = |p: &std::path::Path| std::fs::read_to_string(p).map_err(|e| e.to_string());
    let a = crate::analyze_project(&mut map, &spec, &read).into_analysis();
    let file = (0..map.len())
        .map(|i| FileId(i as u32))
        .find(|f| map.file(*f).path.ends_with("main.ouro"))
        .expect("main.ouro");
    let src = map.text(file);
    let pos = src.find("field_names point_fields").expect("the use");
    let found = crate::lsp::nav::at(&a, file, pos + 2).expect("something at the use");
    assert_eq!(
        found.hover.as_deref(),
        Some("macro field_names(use: Use) -> Syntax")
    );
    let def = found.definition.expect("a definition");
    assert!(map.file(def.file).path.ends_with("tools.ouro"));
}

#[test]
fn library_builds_are_named_apart_and_cleanup_skips_ones_in_use() {
    use super::run::{lib_key, lock_shared, remove_older};
    assert_ne!(lib_key("a.b"), lib_key("a_b"));
    let parent = std::env::temp_dir().join(format!("ouro_cleanup_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let key = lib_key("tools");
    let dir = |hash: &str| parent.join(format!("{key}_{hash}"));
    let (new, old, busy) = (
        dir("0000000000000001"),
        dir("0000000000000002"),
        dir("0000000000000003"),
    );
    let other = parent.join(format!("{}_0000000000000004", lib_key("tools.x")));
    for d in [&new, &old, &other] {
        drop(lock_shared(d).expect("a lock"));
    }
    let _in_use = lock_shared(&busy).expect("a lock");
    let id = new.file_name().unwrap().to_string_lossy().into_owned();
    remove_older(&parent, &key, &id);
    assert!(new.is_dir() && busy.is_dir() && other.is_dir());
    assert!(!old.exists());
    let _ = std::fs::remove_dir_all(&parent);
}

#[test]
fn quotes_rename_each_name_only_in_its_scope() {
    set_counter(1);
    let t = template_of("macro m(use: Use) -> Syntax:\n    quote q:\n        total = limit + 1\n        ys = [limit for limit in items]\n        return total\n    return q\n");
    assert_eq!(
        shape_of(&fill(t, Vec::new())),
        "stmts:(let:(name:total__1 absent: binary:(name:limit op:+ int:1) absent:) \
         let:(name:ys__3 absent: comp:(name:limit__2 comp_for:(name:limit__2 name:items)) absent:) \
         return:(name:total__1))"
    );
}

/// The node a macro's `quote q:` statement makes, as the compiled macro builds it.
fn template_of(src: &str) -> Node {
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    use crate::pipeline::tree::{v, Kind};
    let decl = v::DeclParts(&out.tree[0]);
    assert_eq!(decl.kind(), Kind::Macro, "a macro first");
    let body = decl.body().expect("a body");
    let value = match body.stmts().next() {
        Some(v::Stmt::Let(l)) => Some(l.value()),
        Some(v::Stmt::Return(r)) => r.value(),
        _ => None,
    };
    let Some(v::Expr::Quote(q)) = value else {
        panic!("a quote");
    };
    super::codegen::template(q)
}

fn shape_of(n: &Node) -> String {
    if n.children.is_empty() {
        return format!("{}:{}", n.kind, n.text);
    }
    let kids: Vec<String> = n.children.iter().map(shape_of).collect();
    format!("{}:{}({})", n.kind, n.text, kids.join(" "))
}

#[test]
fn a_quote_can_hold_a_hole_where_a_declaration_has_a_name() {
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    quote q:\n        {\"k\"} = 1\n        {more}\n        def f(self, {..ps}) -> None:\n            pass\n    return q\n",
    );
    let shape = shape_of(&t);
    assert!(
        shape.starts_with("decls:(value:(keyword:value name:{0} "),
        "{shape}"
    );
    assert!(shape.contains(" hole:1 "), "{shape}");
    assert!(
        shape.contains("params:(param:(name:self absent: absent:) hole:2)"),
        "{shape}"
    );
}

#[test]
fn a_quote_can_hold_fields_and_properties_named_by_holes() {
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    quote q:\n        {n}: int = 1\n        property {p}(self) -> int:\n            return 1\n    return q\n",
    );
    let kinds: Vec<(&str, &str)> = t
        .children
        .iter()
        .map(|c| {
            let name = c.children.iter().find(|k| k.kind == Kind::Name);
            (c.kind.name(), name.map_or("", |n| n.text.as_str()))
        })
        .collect();
    assert_eq!(kinds, [("field", "{0}"), ("property", "{1}")]);
}

#[test]
fn a_hole_names_a_local_in_a_quoted_function() {
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    quote q:\n        def f() -> None:\n            {n} = {v}\n    return q\n",
    );
    let name = || Hole::One(Node::leaf(Kind::Name, "x", 5));
    let value = Hole::One(Node::leaf(Kind::Int, "2", 6));
    let shape = shape_of(&fill(t, vec![name(), value]));
    assert!(
        shape.contains("block:(let:(name:x absent: int:2 absent:))"),
        "{shape}"
    );
}

#[test]
fn a_hole_names_a_keyword_argument() {
    let t = template_of("macro m(use: Use) -> Syntax:\n    return quote: f({k}=1, {..rest})\n");
    assert_eq!(
        shape_of(&t),
        "call:(name:f arg:(name:{0} int:1) arg:(absent: hole:1))"
    );
}

#[test]
fn a_quote_keeps_the_names_it_declares_and_renames_its_locals() {
    set_counter(5);
    let t = template_of("macro m(use: Use) -> Syntax:\n    quote q:\n        def table() -> int:\n            x = 1\n            return x\n        limit = 1\n    return q\n");
    let filled = fill(t, Vec::new());
    let shape = shape_of(&filled);
    assert!(
        shape.starts_with("decls:(def:(keyword:def name:table "),
        "{shape}"
    );
    assert!(
        shape.contains("block:(let:(name:x__5 absent: int:1 absent:) return:(name:x__5))"),
        "{shape}"
    );
    assert!(
        shape.contains("value:(keyword:value name:limit "),
        "{shape}"
    );
}

#[test]
fn parameter_holes_splice_parameters_and_declaration_holes_splice_members() {
    let param = |n: &str| Node::new(Kind::Param, n, vec![Node::leaf(Kind::Absent, "", -1); 2], 4);
    let params = Node::new(Kind::Params, "", vec![Node::leaf(Kind::Hole, "0", -1)], -1);
    let members = Node::new(Kind::Members, "", vec![Node::leaf(Kind::Hole, "1", -1)], -1);
    let out = fill(
        Node::new(Kind::Tuple, "", vec![params, members], -1),
        vec![
            Hole::Many(vec![param("a"), param("b")]),
            Hole::One(Node::new(
                Kind::Decls,
                "",
                vec![Node::leaf(Kind::Def, "f", 5), Node::leaf(Kind::Def, "g", 6)],
                -1,
            )),
        ],
    );
    let texts: Vec<Vec<&str>> = out
        .children
        .iter()
        .map(|c| c.children.iter().map(|k| k.text.as_str()).collect())
        .collect();
    assert_eq!(texts, [vec!["a", "b"], vec!["f", "g"]]);
}

#[test]
fn settings_splice_into_a_call_as_keyword_arguments() {
    let absent = || Node::leaf(Kind::Absent, "", -1);
    let name = |t: &str, at| Node::leaf(Kind::Name, t, at);
    let setting = Node::new(
        Kind::Param,
        "",
        vec![name("name", 4), absent(), Node::leaf(Kind::Str, "Ann", 4)],
        4,
    );
    let line = Node::new(
        Kind::Let,
        "",
        vec![
            name("bio", 5),
            absent(),
            Node::leaf(Kind::Str, "x", 5),
            absent(),
        ],
        5,
    );
    let t = template_of("macro m(use: Use) -> Syntax:\n    return quote: f({..s})\n");
    let out = fill(t, vec![Hole::Many(vec![setting, line])]);
    assert_eq!(
        shape_of(&out),
        "call:(name:f arg:(name:name str:Ann) arg:(name:bio str:x))"
    );
}

#[test]
fn a_hole_of_the_wrong_kind_in_a_name_is_an_error_at_the_hole() {
    let t = template_of("macro m(use: Use) -> Syntax:\n    quote q:\n        def {n}() -> None:\n            pass\n    return q\n");
    let call = Node::new(Kind::Call, "", vec![Node::leaf(Kind::Name, "f", -1)], 9);
    let out = fill(t, vec![Hole::One(call)]);
    assert_eq!(out.kind, Kind::Error);
    assert_eq!(out.text, "a name goes here, and this hole is a `call` node");
}

#[test]
fn nodes_built_for_the_user_stand_at_the_use() {
    let use_span = Span::new(FileId(1), 40, 60);
    let mut mark = 0;
    let mut expansions: HashMap<Span, Expansion> = HashMap::new();
    let mut dec = Dec {
        spans: &[],
        own: usize::MAX,
        used: HashSet::new(),
        use_span,
        next_mark: &mut mark,
        expansions: &mut expansions,
        expansion: Expansion {
            macro_name: "test".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
            blame: None,
        },
        macro_src: Some((FileId(2), "macro m")),
        diags: Vec::new(),
    };
    let at = dec.span(ouro_syntax::macros::USER);
    assert_eq!((at.file, at.start, at.end), (FileId(1), 40, 60));
    assert_ne!(at.mark, 0);
}

#[test]
fn a_use_of_a_word_that_isnt_a_macro_is_an_error() {
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("/proj/main.ouro");
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let text = "frob thing(x=1):\n    return 2\n\n\ndef main() -> None:\n    print(\"a\")\n";
    let read = |p: &Path| -> Result<String, String> {
        if p == Path::new("/proj/main.ouro") {
            Ok(text.to_string())
        } else {
            Err("missing".to_string())
        }
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let found: Vec<&str> = a.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(found, ["`frob` isn't a macro"]);
}

#[test]
fn quote_statement_binds_the_quote_like_a_let() {
    set_counter(7);
    let src = "macro m(use: Use) -> Syntax:\n    quote body:\n        x = {v}\n        return x\n    return body\n";
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    use crate::pipeline::tree::v;
    let body = v::DeclParts(&out.tree[0]).body().expect("a body");
    let stmts: Vec<_> = body.stmts().collect();
    let v::Stmt::Let(l) = stmts[0] else {
        panic!("a let first");
    };
    assert!(matches!(l.target(), v::Target::Name(n) if n.text() == "body"));
    let v::Expr::Quote(q) = l.value() else {
        panic!("a quote value");
    };
    let filled = fill(
        super::codegen::template(q),
        vec![Hole::One(Node::leaf(Kind::Name, "x", 3))],
    );
    assert_eq!(
        shape_of(&filled),
        "stmts:(let:(name:x__7 absent: name:x absent:) return:(name:x__7))"
    );
}

#[test]
fn quote_statement_needs_a_block() {
    let out = parse(
        FileId(0),
        "macro m(use: Use) -> Syntax:\n    quote body: 1\n    return body\n",
    );
    assert_eq!(
        out.diagnostics[0].message,
        "expected an indented block after `quote name:`, found `1`"
    );
}

fn module(name: &str, file: u32) -> crate::driver::source::ModuleInfo {
    crate::driver::source::ModuleInfo {
        name: name.into(),
        file: FileId(file),
        decls: 0..0,
        imports: Vec::new(),
        library: false,
    }
}

fn parsed(file: u32, src: &str) -> Vec<ouro_syntax::Node> {
    let out = parse(FileId(file), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    out.tree
}

fn read(
    done: &[Vec<ouro_syntax::Node>],
    made_by: &[HashMap<String, ouro_syntax::Node>],
    m: usize,
    enc: &mut Enc,
    asked: &Node,
) -> Node {
    let pending = HashSet::new();
    let unexpanded = HashSet::new();
    let mut reading = super::collect::Reading {
        contributions: &[],
        pending: &pending,
        unexpanded: &unexpanded,
        made_by,
        own_on: None,
        deferred: false,
    };
    let infos = [module("a", 0), module("b", 1)];
    super::collect::definition(done, &infos, m, enc, asked, &mut reading)
}

#[test]
fn a_definition_made_by_a_use_comes_with_the_use() {
    let made = parsed(0, "def post() -> int:\n    return 1\n");
    let used = parsed(0, "route post:\n    pass\n");
    assert_eq!(used[0].kind, Kind::Use);
    let made_by = [HashMap::from([("post".to_string(), used[0].clone())])];
    let mut enc = Enc::user();
    let asked = Node::leaf(Kind::Name, "post", -1);
    let reply = read(&[made], &made_by, 0, &mut enc, &asked);
    assert_eq!(reply.kind, Kind::Pair);
    assert_eq!(reply.children[0].kind, Kind::Def);
    assert_eq!(reply.children[1].kind, Kind::Use);

    let reply = read(&[Vec::new()], &made_by, 0, &mut enc, &asked);
    assert_eq!(reply.children[0].kind, Kind::Absent);
    assert_eq!(reply.children[1].kind, Kind::Use);
}

#[test]
fn a_name_is_looked_up_in_the_module_it_was_written_in() {
    let written_in_a = parsed(0, "def a() -> int:\n    return 1\n");
    let other = parsed(1, "def b() -> int:\n    return 2\n");
    let mut enc = Enc::user();
    let asked = enc.wire(&ouro_syntax::Node::leaf(
        Kind::Name,
        "a",
        written_in_a[0].span,
    ));
    let reply = read(
        &[written_in_a, other],
        &[HashMap::new(), HashMap::new()],
        1,
        &mut enc,
        &asked,
    );
    assert_eq!(reply.kind, Kind::Def);
}

#[test]
fn spans_of_a_definition_are_copied_each_time_they_come_back() {
    let spans = [Span::new(FileId(0), 0, 3), Span::new(FileId(0), 4, 9)];
    let mut mark = 0;
    let mut expansions: HashMap<Span, Expansion> = HashMap::new();
    let mut dec = Dec {
        spans: &spans,
        own: 1,
        used: HashSet::new(),
        use_span: spans[0],
        next_mark: &mut mark,
        expansions: &mut expansions,
        expansion: Expansion {
            macro_name: "test".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
            blame: None,
        },
        macro_src: None,
        diags: Vec::new(),
    };
    assert_eq!(dec.span(0), spans[0]);
    assert_ne!(dec.span(0), spans[0]);
    assert_eq!(dec.span(1).mark, 2);
    assert_eq!(dec.span(1).mark, 3);
}

#[test]
fn a_decoded_blame_marks_the_spans_of_its_expression() {
    let spans = [
        Span::new(FileId(0), 0, 3),
        Span::new(FileId(0), 4, 9),
        Span::new(FileId(0), 10, 14),
    ];
    let mut mark = 0;
    let mut expansions: HashMap<Span, Expansion> = HashMap::new();
    let mut dec = Dec {
        spans: &spans,
        own: usize::MAX,
        used: HashSet::new(),
        use_span: spans[0],
        next_mark: &mut mark,
        expansions: &mut expansions,
        expansion: Expansion {
            macro_name: "test".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
            blame: None,
        },
        macro_src: None,
        diags: Vec::new(),
    };
    let inner = Node::leaf(Kind::Name, "v", 1);
    let at = Node::leaf(Kind::Name, "p", 2);
    let blame = Node::new(Kind::Blame, "why", vec![inner, at], 0);
    let out = dec.expr(&blame);
    assert!(dec.diags.is_empty(), "{:#?}", dec.diags);
    assert_eq!(out.kind, Kind::Name);
    assert_ne!(out.span, spans[1]);
    assert_eq!((out.span.start, out.span.end), (4, 9));
    let x = &expansions[&out.span];
    assert_eq!(x.blame, Some((spans[2], "why".to_string())));
}

#[test]
fn blame_diagnostics_moves_errors_to_the_blamed_node_with_the_note() {
    use crate::driver::diag::Diagnostic;
    let at = Span::new(FileId(0), 10, 14);
    let a = Span::new(FileId(0), 4, 9).marked(1);
    let b = Span::new(FileId(0), 5, 6).marked(2);
    let plain = Span::new(FileId(0), 20, 25);
    let x = Expansion {
        macro_name: "test".into(),
        code: None,
        at_use: None,
        op_span: None,
        contract: false,
        blame: Some((at, "why".to_string())),
    };
    let expansions = HashMap::from([(a, x.clone()), (b, x)]);
    let mut diags = vec![
        Diagnostic::error(a, "expected `int`, found `str`"),
        Diagnostic::error(b, "expected `int`, found `str`"),
        Diagnostic::error(plain, "other"),
    ];
    super::blame_diagnostics(&mut diags, &expansions);
    let found: Vec<_> = diags
        .iter()
        .map(|d| (d.span, d.message.as_str(), d.primary_label.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (at, "expected `int`, found `str`", Some("why".to_string())),
            (plain, "other", None),
        ]
    );
}

#[test]
fn a_label_in_code_made_from_a_use_points_at_the_use() {
    use crate::driver::diag::Diagnostic;
    let used = Span::new(FileId(0), 10, 14);
    let made = Span::new(FileId(1), 4, 9).marked(1);
    let x = Expansion {
        macro_name: "test".into(),
        code: None,
        at_use: Some(used),
        op_span: None,
        contract: false,
        blame: None,
    };
    let plain = Span::new(FileId(0), 20, 25);
    let mut diags =
        vec![Diagnostic::error(plain, "`x` is already defined").with_label(made, "here")];
    super::label_expansions(&mut diags, &HashMap::from([(made, x)]));
    assert_eq!(diags[0].labels[0].span, used);
}

#[test]
fn the_formatter_prints_a_hole_that_names_a_local_in_a_quoted_function() {
    let src = "def f(value: Syntax) -> Syntax:\n    quote q:\n        def g() -> None:\n            {value} = 1\n\n    return q\n";
    assert_eq!(crate::format_source(src), Ok(src.to_string()));
}
