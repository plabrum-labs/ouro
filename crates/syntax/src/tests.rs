use super::view::{self, Expr};
use super::{validate, FileId, Kind, Node, Span};

fn at(start: usize, end: usize) -> Span {
    Span::new(FileId(0), start, end)
}

fn name(text: &str, start: usize) -> Node {
    Node::leaf(Kind::Name, text, at(start, start + text.len()))
}

fn block(start: usize) -> Node {
    view::Block::new(
        at(start, start + 4),
        vec![view::Pass::new(at(start, start + 4))],
    )
}

#[test]
fn views_read_slots_on_both_sides_of_a_list() {
    // if a: pass elif b: pass else: pass
    let branch = |cond: Node, s: usize| view::Branch::new(at(s, s + 10), cond, block(s + 6));
    let n = view::If::new(
        at(0, 40),
        vec![branch(name("a", 3), 0), branch(name("b", 15), 12)],
        Some(block(36)),
    );
    let v = view::If(&n);
    let conds: Vec<&str> = v
        .branches()
        .map(|b| match b.cond() {
            Expr::Name(n) => n.text(),
            _ => "",
        })
        .collect();
    assert_eq!(conds, ["a", "b"]);
    assert_eq!(v.else_body().map(|b| b.span()), Some(at(36, 40)));
}

#[test]
fn validate_names_the_slot_a_wrong_kind_is_in() {
    let call = view::Call::new(at(0, 4), name("f", 0), vec![view::Pass::new(at(2, 3))]);
    let e = validate(&call).expect_err("a statement among the arguments");
    assert_eq!(
        e.message,
        "a `pass` node where a node of kind `arg` goes (the `args` of a `call`)"
    );
}

#[test]
fn json_keeps_spans_and_marks() {
    let n = view::Attr::new(at(0, 5).marked(7), name("p", 0), name("x", 2).clone());
    let back = Node::from_json(&n.to_json()).expect("valid JSON");
    assert_eq!(back, n);
    assert_eq!(back.span.mark, 7);
}

#[test]
fn a_slot_found_by_name_can_be_changed_without_touching_a_shared_copy() {
    // call f(a, b) with its second argument replaced
    let arg = |n: Node| view::Arg::new(n.span, None, n);
    let n = view::Call::new(
        at(0, 7),
        name("f", 0),
        vec![arg(name("a", 2)), arg(name("b", 5))],
    );
    let mut changed = n.clone();
    *changed.parts_mut("args")[1].part_mut("value") = name("c", 5);
    let texts = |n: &Node| -> Vec<String> {
        n.parts("args")
            .iter()
            .map(|a| a.part("value").text.to_string())
            .collect()
    };
    assert_eq!(texts(&changed), ["a", "c"]);
    assert_eq!(texts(&n), ["a", "b"]);
    assert_eq!(&*changed.part("func").text, "f");
}

#[test]
fn fresh_names_take_numbers_from_the_quote_counter() {
    use super::macros::{counter, fresh, set_counter, USER};
    set_counter(7);
    let a = fresh("v");
    let b = fresh("v");
    assert_eq!((a.text.as_str(), a.at), ("v__7", USER));
    assert_eq!(b.text, "v__8");
    assert_eq!(counter(), 9);
}
