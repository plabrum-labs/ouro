use ouro_rt::syntax::Kind;
use std::collections::{HashMap, HashSet};

use ouro_rt::macros::{fill, set_counter, Hole, Node};

use super::decode::{Dec, Enc, Expansion, Origin};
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

/// Decoding a node the compiler encoded gives back the declaration it came
/// from, except for where its spans are: a node's span can be its parent's.
#[test]
fn declarations_survive_a_trip_through_nodes() {
    let out = parse(FileId(0), crate::pipeline::ast::tests::EVERY_CONSTRUCT);
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    for decl in &out.module.decls {
        let mut enc = Enc::user();
        let wire = enc.wire(&crate::pipeline::ast::lower::decl(decl));
        let node = Node::from_json(&wire.to_json()).expect("valid JSON");
        let Origin::User { spans, .. } = &enc.origin else {
            unreachable!()
        };
        let mut mark = 0;
        let mut expansions: HashMap<Span, Expansion> = HashMap::new();
        let mut dec = Dec {
            spans,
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
            .map(|n| crate::pipeline::ast::lift::decl(&n))
            .unwrap_or_else(|| panic!("{}: {:?}", decl.name.name, dec.diags));
        assert!(dec.diags.is_empty(), "{:#?}", dec.diags);
        assert_eq!(shape(format!("{back:#?}")), shape(format!("{decl:#?}")));
    }
}

#[test]
fn quotes_rename_what_they_bind() {
    set_counter(7);
    let t = template_of(
        "macro m(use: Use) -> Syntax:\n    return quote:\n        x = {v}\n        return x\n",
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
    let t = template_of("macro m(use: Use) -> Syntax:\n    return quote:\n        total = limit + 1\n        ys = [limit for limit in items]\n        return total\n");
    assert_eq!(
        shape_of(&fill(t, Vec::new())),
        "stmts:(let:(name:total__1 absent: binary:(name:limit op:+ int:1) absent:) \
         let:(name:ys__3 absent: comp:(name:limit__2 comp_for:(name:limit__2 name:items)) absent:) \
         return:(name:total__1))"
    );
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
        "macro m(use: Use) -> Syntax:\n    return quote:\n        {n}: int = 1\n        property {p}(self) -> int:\n            return 1\n",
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
    let t = template_of("macro m(use: Use) -> Syntax:\n    return quote:\n        def table() -> int:\n            x = 1\n            return x\n        limit = 1\n");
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
    let t = template_of("macro m(use: Use) -> Syntax:\n    return quote:\n        def {n}() -> None:\n            pass\n");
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
