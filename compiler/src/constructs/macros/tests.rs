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
    "paren",
    "unary",
    "binary",
    "list",
    "tuple",
    "spread",
    "comp",
    "comp_for",
    "comp_if",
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
    "args",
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
    out.push(n.kind.clone());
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

#[test]
fn declarations_survive_a_trip_through_nodes() {
    let src = "\
record P implements Eq:
    x: int
    tags: list[str] = []

    def f(self, n: int) -> str | None raises ValueError:
        y = [a * 2 for a in [n, -n] if a > 0]
        match n:
            case 0 | 1:
                return f\"{self.x:>5} {y[0]}\"
            case _:
                pass
        with open_it() as h:
            raise ValueError(message=\"no\") if n > 3 else None
        return (fn(q) => q)(\"s\")
";
    let out = parse(FileId(0), src);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let decl = &out.module.decls[0];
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
    let back = dec.decl(&node).expect("a declaration");
    assert!(dec.diags.is_empty(), "{:#?}", dec.diags);
    assert_eq!(shape(format!("{back:#?}")), shape(format!("{decl:#?}")));
}

#[test]
fn quotes_rename_what_they_bind() {
    set_counter(7);
    let x = |at: i64| Node::leaf("name", "x", at);
    let template = Node::new(
        "block",
        "",
        vec![
            Node::new(
                "let",
                "x",
                vec![Node::leaf("absent", "", -1), Node::leaf("hole", "0", -1)],
                -1,
            ),
            Node::new("return", "", vec![x(-1)], -1),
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
fn a_failed_background_build_is_reported_until_its_rust_changes() {
    use super::run::{build_elsewhere, lib_key};
    let dir = std::env::temp_dir().join(format!("ouro_failed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let exe = dir.join("macro");
    let start = std::time::Instant::now();
    let msg = loop {
        let m = build_elsewhere(
            "broken",
            "fn main( {",
            dir.clone(),
            lib_key("broken"),
            exe.clone(),
        );
        if !m.contains("is being built") || start.elapsed().as_secs() > 120 {
            break m;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert!(
        msg.contains("couldn't build the macro library `broken`"),
        "{msg}"
    );
    let again = build_elsewhere("broken", "fn main( {", dir.clone(), lib_key("broken"), exe);
    assert_eq!(again, msg);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quotes_rename_each_name_only_in_its_scope() {
    set_counter(1);
    let name = |t: &str| Node::leaf("name", t, -1);
    let absent = || Node::leaf("absent", "", -1);
    // total = limit + 1
    // ys = [limit for limit in items]
    // return total
    let total = Node::new(
        "let",
        "total",
        vec![
            absent(),
            Node::new(
                "binary",
                "+",
                vec![name("limit"), Node::leaf("int", "1", -1)],
                -1,
            ),
            absent(),
        ],
        -1,
    );
    let comp = Node::new(
        "comp",
        "",
        vec![
            name("limit"),
            Node::new("comp_for", "limit", vec![name("items")], -1),
        ],
        -1,
    );
    let ys = Node::new("let", "ys", vec![absent(), comp, absent()], -1);
    let ret = Node::new("return", "", vec![name("total")], -1);
    let filled = fill(Node::new("block", "", vec![total, ys, ret], -1), Vec::new());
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
