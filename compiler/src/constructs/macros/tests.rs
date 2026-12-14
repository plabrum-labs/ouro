use ouro_rt::syntax::Kind;
use std::collections::{HashMap, HashSet};

use ouro_rt::macros::{fill, set_counter, Hole, Node};

use super::decode::{Dec, Expansion};
use super::encode::{Enc, Origin};
use crate::driver::span::{FileId, Span};
use crate::pipeline::parser::parse;

/// Every node kind: the cases of `Kind` in the `macros` module.
const KINDS: &[&str] = &[
    "absent",
    "error",
    "stmts",
    "decls",
    "int",
    "float",
    "str",
    "bool",
    "none",
    "name",
    "fstr",
    "fstr_lit",
    "fstr_expr",
    "spec",
    "call",
    "arg",
    "field",
    "index",
    "slice",
    "paren",
    "unary",
    "binary",
    "list",
    "tuple",
    "spread",
    "comp",
    "comp_for",
    "comp_if",
    "dict",
    "dict_comp",
    "cond",
    "lambda",
    "hole",
    "quote",
    "error_expr",
    "t_name",
    "t_none",
    "t_union",
    "t_fn",
    "t_paren",
    "t_param",
    "t_error",
    "types",
    "raises",
    "lends",
    "let",
    "except",
    "return",
    "if",
    "branch",
    "pass",
    "expr_stmt",
    "raise",
    "try",
    "except_arm",
    "match",
    "case",
    "yield",
    "with",
    "stmt_error",
    "block",
    "p_wild",
    "p_bind",
    "p_lit",
    "p_none",
    "p_ctor",
    "parg",
    "pargs",
    "p_or",
    "p_as",
    "p_paren",
    "p_tuple",
    "p_list",
    "p_error",
    "patterns",
    "rest",
    "param",
    "params",
    "tparam",
    "tparams",
    "doc",
    "private",
    "implements",
    "members",
    "const",
    "variants",
    "variant",
    "fields",
    "parens",
    "form_head",
    "def",
    "record",
    "property",
    "type",
    "value",
    "enum",
    "contract",
    "module",
    "posting",
    "use",
    "macro",
    "impl",
    "args",
    "default",
    "derive",
    "extern",
    "stub",
];

#[test]
fn every_node_kind_is_a_case_of_kind() {
    let src = crate::driver::source::library::source("macros").expect("the macros module");
    let start = src.find("enum Kind").expect("enum Kind");
    let cases: Vec<String> = src[start..]
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with("    "))
        .map(|l| super::codegen::wire_kind(l.trim()))
        .collect();
    let mut want: Vec<&str> = KINDS.to_vec();
    want.sort_unstable();
    let mut got: Vec<&str> = cases.iter().map(String::as_str).collect();
    got.sort_unstable();
    assert_eq!(got, want);
}

fn kinds_in(n: &Node, out: &mut Vec<String>) {
    out.push(n.kind.name().to_string());
    for c in &n.children {
        kinds_in(c, out);
    }
}

#[test]
fn builtins_are_current() {
    let current = include_str!("../../../../builtins/src/generated.rs");
    let fresh = super::builtins_rust().expect("the built-in macros compile");
    assert!(
        fresh == current,
        "builtins/src/generated.rs is stale: run `just builtins`"
    );
}

/// `{:#?}` of an AST without where its spans are: decoding keeps the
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

posting Rule(Invoice):
    id = "rule"

    def entries(invoice):
        return []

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
"#;

/// Decoding a node the compiler encoded gives back the declaration it came
/// from, except for where its spans are: a node's span can be its parent's.
#[test]
fn declarations_survive_a_trip_through_nodes() {
    let out = parse(FileId(0), EVERY_CONSTRUCT);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    for decl in &out.module.decls {
        let mut enc = Enc::user();
        let node = Node::from_json(&enc.decl(decl).to_json()).expect("valid JSON");
        let mut kinds = Vec::new();
        kinds_in(&node, &mut kinds);
        let unknown: Vec<&String> = kinds
            .iter()
            .filter(|k| !KINDS.contains(&k.as_str()))
            .collect();
        assert!(unknown.is_empty(), "kinds missing from KINDS: {unknown:?}");
        let Origin::User { spans, .. } = &enc.origin else {
            unreachable!()
        };
        let mut mark = 0;
        let mut expansions: HashMap<Span, Expansion> = HashMap::new();
        let mut dec = Dec {
            spans,
            saved: &[],
            used: HashSet::new(),
            use_span: decl.span,
            next_mark: &mut mark,
            expansions: &mut expansions,
            expansion: Expansion {
                macro_name: "test".into(),
                code: None,
                at_use: None,
                op_span: None,
                contract: false,
            },
            macro_src: None,
            diags: Vec::new(),
        };
        let back = dec
            .decl(&node)
            .unwrap_or_else(|| panic!("{}: {:?}", decl.name.name, dec.diags));
        assert!(dec.diags.is_empty(), "{:#?}", dec.diags);
        assert_eq!(shape(format!("{back:#?}")), shape(format!("{decl:#?}")));
    }
}

#[test]
fn quotes_rename_what_they_bind() {
    set_counter(7);
    let x = |at: i64| Node::leaf(Kind::Name, "x", at);
    let template = Node::new(
        Kind::Block,
        "",
        vec![
            Node::new(
                Kind::Let,
                "x",
                vec![
                    Node::leaf(Kind::Absent, "", -1),
                    Node::leaf(Kind::Hole, "0", -1),
                ],
                -1,
            ),
            Node::new(Kind::Return, "", vec![x(-1)], -1),
        ],
        -1,
    );
    let filled = fill(template, vec![Hole::One(x(3))]);
    let value = &filled.children[0].children[1];
    let returned = &filled.children[1].children[0];
    assert_eq!(filled.children[0].text, "x__7");
    assert_eq!(returned.text, "x__7");
    // The hole is the user's `x`, which the quote's `x` doesn't capture.
    assert_eq!((value.text.as_str(), value.at), ("x", 3));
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
    let name = |t: &str| Node::leaf(Kind::Name, t, -1);
    let absent = || Node::leaf(Kind::Absent, "", -1);
    // total = limit + 1
    // ys = [limit for limit in items]
    // return total
    let total = Node::new(
        Kind::Let,
        "total",
        vec![
            absent(),
            Node::new(
                Kind::Binary,
                "+",
                vec![name("limit"), Node::leaf(Kind::Int, "1", -1)],
                -1,
            ),
            absent(),
        ],
        -1,
    );
    let comp = Node::new(
        Kind::Comp,
        "",
        vec![
            name("limit"),
            Node::new(Kind::CompFor, "limit", vec![name("items")], -1),
        ],
        -1,
    );
    let ys = Node::new(Kind::Let, "ys", vec![absent(), comp, absent()], -1);
    let ret = Node::new(Kind::Return, "", vec![name("total")], -1);
    let filled = fill(
        Node::new(Kind::Block, "", vec![total, ys, ret], -1),
        Vec::new(),
    );
    let [total, ys, ret] = &filled.children[..] else {
        panic!("three statements");
    };
    assert_eq!(total.children[1].children[0].text, "limit");
    let comp = &ys.children[1];
    assert_eq!(comp.children[0].text, comp.children[1].text);
    assert_ne!(comp.children[1].text, "limit");
    assert_eq!(comp.children[1].children[0].text, "items");
    assert_eq!(ret.children[0].text, total.text);
    assert_ne!(total.text, "total");
}

/// The node a macro's `return quote:` makes, as the compiled macro builds it.
fn template_of(src: &str) -> Node {
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let crate::pipeline::ast::DeclHead::Macro = out.module.decls[0].head else {
        panic!("a macro first");
    };
    let body = out.module.decls[0].body.as_ref().expect("a body");
    let crate::pipeline::ast::StmtKind::Return(Some(e)) = &body.stmts[0].kind else {
        panic!("a return first");
    };
    let crate::pipeline::ast::ExprKind::Quote(q) = &e.kind else {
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
        "macro m(use: Use) -> Syntax:\n    return quote:\n        {\"k\"} = 1\n        {more}\n        def f(self, {..ps}) -> None:\n            pass\n",
    );
    let shape = shape_of(&t);
    assert!(shape.starts_with("decls:(value:{0}("), "{shape}");
    assert!(shape.contains(" hole:1 "), "{shape}");
    assert!(
        shape.contains("params:(param:self(absent: absent:) hole:2)"),
        "{shape}"
    );
}

#[test]
fn a_quote_can_hold_fields_and_properties_named_by_holes() {
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    return quote:\n        {n}: int = 1\n        property {p}(self) -> int:\n            return 1\n",
    );
    let kinds: Vec<(&str, &str)> = t
        .children
        .iter()
        .map(|c| (c.kind.name(), c.text.as_str()))
        .collect();
    assert_eq!(kinds, [("field", "{0}"), ("property", "{1}")]);
}

#[test]
fn a_hole_names_a_keyword_argument() {
    let t = template_of("macro m(use: Use) -> Syntax:\n    return quote: f({k}=1, {..rest})\n");
    assert_eq!(shape_of(&t), "call:(name:f arg:{0}(int:1) arg:(hole:1))");
}

#[test]
fn a_quote_keeps_the_names_it_declares_and_renames_its_locals() {
    set_counter(5);
    let name = |t: &str| Node::leaf(Kind::Name, t, -1);
    let absent = || Node::leaf(Kind::Absent, "", -1);
    let local = Node::new(
        Kind::Let,
        "x",
        vec![absent(), Node::leaf(Kind::Int, "1", -1), absent()],
        -1,
    );
    let ret = Node::new(Kind::Return, "", vec![name("x")], -1);
    let body = Node::new(Kind::Block, "", vec![local, ret], -1);
    let mut kids = vec![absent(); 18];
    kids[10] = body;
    let def = Node::new(Kind::Def, "table", kids.clone(), -1);
    let value = Node::new(Kind::Value, "limit", vec![absent(); 18], -1);
    let filled = fill(Node::new(Kind::Decls, "", vec![def, value], -1), Vec::new());
    assert_eq!(filled.children[0].text, "table");
    assert_eq!(filled.children[1].text, "limit");
    let block = &filled.children[0].children[10];
    assert_eq!(block.children[0].text, "x__5");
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
    let setting = Node::new(
        Kind::Param,
        "name",
        vec![
            Node::leaf(Kind::Absent, "", -1),
            Node::leaf(Kind::Str, "Ann", 4),
        ],
        4,
    );
    let line = Node::new(
        Kind::Let,
        "bio",
        vec![
            Node::leaf(Kind::Absent, "", -1),
            Node::leaf(Kind::Str, "x", 5),
            Node::leaf(Kind::Absent, "", -1),
        ],
        5,
    );
    let arg = Node::new(Kind::Arg, "", vec![Node::leaf(Kind::Hole, "0", -1)], -1);
    let call = Node::new(
        Kind::Call,
        "",
        vec![Node::leaf(Kind::Name, "f", -1), arg],
        -1,
    );
    let out = fill(call, vec![Hole::Many(vec![setting, line])]);
    assert_eq!(
        shape_of(&out),
        "call:(name:f arg:name(str:Ann) arg:bio(str:x))"
    );
}

#[test]
fn a_hole_of_the_wrong_kind_in_a_name_is_an_error_at_the_hole() {
    let def = Node::new(
        Kind::Def,
        "{0}",
        vec![Node::leaf(Kind::Absent, "", -1); 18],
        -1,
    );
    let call = Node::new(Kind::Call, "", vec![Node::leaf(Kind::Name, "f", -1)], 9);
    let out = fill(def, vec![Hole::One(call)]);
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
        saved: &[],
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
        },
        macro_src: Some((FileId(2), "macro m")),
        diags: Vec::new(),
    };
    let at = dec.span(ouro_rt::macros::USER);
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
