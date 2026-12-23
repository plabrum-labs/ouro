use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{analyze_project, ProjectAnalysis, ProjectSpec, SourceMap};

const HEAD: &str = "from orm import Session, load, model, update, where\n\n\n";

const USER: &str =
    "model User(table=\"users\"):\n    id: UserId\n    handle: str\n    bio: str = \"\"\n\n\n";

const POST: &str = "model Post(table=\"posts\"):\n    id: PostId\n    author: User\n    text: str\n    reply_to: PostId | None = None\n\n\n";

fn project(files: &[(&str, &str)]) -> (SourceMap, ProjectAnalysis) {
    let path = |name: &str| PathBuf::from(format!("/proj/{name}.ouro"));
    let texts: HashMap<_, _> = files
        .iter()
        .map(|(name, text)| (path(name), text.to_string()))
        .collect();
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: files.iter().map(|(name, _)| path(name)).collect(),
        entry: Some(path("main")),
    };
    let read = |p: &Path| texts.get(p).cloned().ok_or_else(|| "missing".to_string());
    let mut map = SourceMap::new();
    let a = analyze_project(&mut map, &spec, &read);
    (map, a)
}

fn analyzed(src: &str) -> (Vec<String>, String) {
    let (map, a) = project(&[("main", &format!("{HEAD}{src}"))]);
    let errors: Vec<String> = a
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.clone())
        .collect();
    let rust = if errors.is_empty() {
        crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map)
    } else {
        String::new()
    };
    (errors, rust)
}

fn errors(src: &str) -> Vec<String> {
    analyzed(src).0
}

/// Each error's message and the source text it points at.
fn errors_at(src: &str) -> Vec<(String, String)> {
    let text = format!("{HEAD}{src}");
    let (_, a) = project(&[("main", &text)]);
    a.diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| {
            let at = text.get(d.span.start..d.span.end).unwrap_or("").to_string();
            (d.message.clone(), at)
        })
        .collect()
}

fn main_with(body: &str) -> String {
    format!("{USER}{POST}def f(session: Session, user: User, post: Post) -> None:\n{body}\n\ndef main() -> None:\n    pass\n")
}

#[test]
fn a_model_stores_a_relationship_as_the_related_id() {
    let src = main_with("    a: int = post.author_id\n    b: int = post.author\n");
    assert_eq!(
        errors(&src),
        [
            "expected `int`, found `UserId`",
            "expected `int`, found `User | None`"
        ]
    );
}

#[test]
fn a_model_can_relate_to_one_declared_after_it() {
    let src = format!("{POST}{USER}def main() -> None:\n    pass\n");
    assert_eq!(errors(&src), Vec::<String>::new());
}

#[test]
fn a_model_needs_a_table_and_an_id() {
    let src = "model A:\n    id: AId\n\n\nmodel B(table=\"bs\"):\n    name: str\n\n\nmodel C(table=\"cs\"):\n    id: int\n";
    assert_eq!(
        errors(src),
        [
            "a model needs its table's name, as in `model User(table=\"users\")`",
            "a model needs an `id` field, as in `id: UserId`",
            "the `id` field's type is a new name for the model's ids, as in `id: UserId`",
        ]
    );
}

#[test]
fn a_column_is_a_scalar_an_id_or_a_model() {
    let src = "record Note:\n    text: str\n\n\nmodel A(table=\"as\"):\n    id: AId\n    tags: list[str]\n    note: Note\n";
    assert_eq!(
        errors(src),
        [
            "a column is an int, float, bool, str, an id type or a model",
            "`Note` can't be a column: use int, float, bool, str, an id type or a model",
        ]
    );
}

#[test]
fn a_relationship_cant_be_optional() {
    let src =
        format!("{USER}model Post(table=\"posts\"):\n    id: PostId\n    author: User | None\n");
    assert_eq!(
        errors(&src),
        ["a relationship can't be optional yet; store the id instead: `author_id: UserId | None`"]
    );
}

#[test]
fn delete_takes_a_row() {
    let src = main_with("    session.delete(5)\n");
    assert_eq!(
        errors(&src),
        ["`int` can't be used for `T`, which must implement `Model[K]`"]
    );
}

#[test]
fn a_models_schema_carries_its_columns_types_and_references() {
    let (_, rust) = analyzed(&main_with("    pass\n"));
    let column = |name: &str, ty: &str, optional: bool, references: &str| {
        format!("v_name: ::ouro_rt::Str::from(\"{name}\"), v_type: crate::m5_sql::e_SqlType(::std::rc::Rc::new(crate::m5_sql::d_SqlType::c_{ty})), v_optional: {optional}, v_references: {references} }}")
    };
    let some = |t: &str| format!("::std::option::Option::Some(::ouro_rt::Str::from(\"{t}\"))");
    let none = "{ let _: () = (); ::std::option::Option::None }";
    for spec in [
        column("handle", "Text", false, none),
        column("author_id", "Int", false, &some("users")),
        column("reply_to", "Int", true, &some("posts")),
    ] {
        assert!(rust.contains(&spec), "{spec}\n{rust}");
    }
}

#[test]
fn methods_that_can_trap_take_the_callers_location() {
    let (_, rust) = analyzed(&main_with(
        "    u = session.add(User(handle=\"a\", bio=\"\"))\n",
    ));
    assert!(
        rust.contains("f_unsaved() })), &::ouro_rt::Loc { file: __FILE, line: 18, col: 9 })"),
        "{rust}"
    );
}

#[test]
fn a_field_named_outside_a_call_is_a_field_value() {
    let src = main_with("    a: int = User.handle\n");
    assert_eq!(errors(&src), ["expected `int`, found `Field[User, str]`"]);
}

#[test]
fn comparing_a_field_with_a_value_makes_a_condition() {
    let src = main_with("    a: int = User.handle == \"x\"\n");
    assert_eq!(errors(&src), ["expected `int`, found `Condition[User]`"]);
    let src = main_with("    a = User.handle > 3\n");
    assert_eq!(
        errors(&src),
        ["can't use `>` on `Field[User, str]` and `int`"]
    );
}

#[test]
fn a_field_of_a_generic_record_takes_its_type_arguments_from_the_context() {
    let page = "record Page[T]:\n    items: list[T]\n\n\n";
    let src = format!("{page}def f() -> None:\n    x: Field[Page[int], list[int]] = Page.items\n    print(x.name)\n\n\ndef main() -> None:\n    f()\n");
    assert_eq!(errors(&src), Vec::<String>::new());
    let src =
        format!("{page}def f() -> None:\n    x = Page.items\n\n\ndef main() -> None:\n    f()\n");
    assert_eq!(
        errors(&src),
        ["can't tell what type `T` is in this use of `Page.items`"]
    );
}

#[test]
fn a_condition_needs_a_value_type_the_database_can_bind() {
    let src =
        "record Tagged:\n    tags: list[int]\n\n\ndef f() -> None:\n    c = Tagged.tags == [1]\n";
    assert_eq!(
        errors(src),
        ["`list[int]` can't be used for `V`, which must implement `SqlValue`"]
    );
}

#[test]
fn query_takes_a_type() {
    let src = main_with("    q = session.query(user)\n");
    assert_eq!(
        errors(&src),
        ["`query` takes a type for `kind`, not a value: write the type's name"]
    );
}

#[test]
fn a_part_of_a_condition_that_reads_no_column_is_worked_out_first() {
    let src =
        main_with("    q = session.query(Post).where(user is None or Post.author_id == user.id)\n")
            .replace("user: User,", "user: User | None,");
    assert_eq!(errors(&src), Vec::<String>::new());
}

#[test]
fn a_condition_can_only_run_what_sql_can() {
    let src = format!(
        "def recent(n: PostId) -> bool:\n    return True\n\n\n{}",
        main_with("    q = session.query(Post).where(recent(Post.id))\n")
    );
    assert_eq!(errors(&src), ["can't run `recent(...)` in the database"]);
}

#[test]
fn a_related_rows_column_needs_no_import_of_its_model() {
    let models = format!("{HEAD}{USER}{POST}");
    let main = "from models import Post\nfrom orm import Session, where\n\n\ndef f(session: Session) -> None:\n    q = session.query(Post)\n    a = q.where(Post.author.handle in [\"a\"] and len(Post.author.handle) > 1)\n    b = q.where(Post.author.handle.lower().contains(\"a\") or Post.author.bio is None)\n\n\ndef main() -> None:\n    pass\n";
    let (_, a) = project(&[("main", main), ("models", &models)]);
    let errors: Vec<_> = a.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_related_rows_column_has_its_columns_type() {
    let src = main_with("    q = session.query(Post).where(Post.author.handle == 3)\n");
    assert_eq!(
        errors(&src),
        ["can't use `==` on `Expr[Post, str]` and `int`"]
    );
}

#[test]
fn a_path_in_a_condition_names_a_column_one_relationship_away() {
    for (path, message) in [
        ("Post.author.nope", "`User` has no column `nope`"),
        ("Post.writer.handle", "`Post` has no relationship `writer`"),
        (
            "Post.text.size",
            "`Post.text` is a column, not a relationship, so it has no `size`",
        ),
        (
            "Post.author.invited_by",
            "`Post.author.invited_by` is a relationship, not a column; use `Post.author.invited_by_id`",
        ),
        (
            "Post.author.invited_by.text",
            "only one relationship can be followed yet, as in `Post.author.handle`",
        ),
    ] {
        let user = USER.replace("    handle: str\n", "    handle: str\n    invited_by: User\n");
        let src = format!("{user}{POST}def f(session: Session) -> None:\n    q = session.query(Post).where({path} == \"a\")\n\ndef main() -> None:\n    pass\n");
        assert_eq!(errors_at(&src), [(message.to_string(), path.to_string())]);
    }
}

#[test]
fn an_empty_list_after_in_takes_the_columns_type() {
    let src = main_with("    q = session.query(Post).where(Post.text not in [])\n");
    assert_eq!(errors(&src), Vec::<String>::new());
}

#[test]
fn a_relationship_given_by_name_suggests_its_id() {
    let src = main_with("    p = Post(author=user, text=\"a\")\n");
    let (_, a) = project(&[("main", &format!("{HEAD}{src}"))]);
    let notes: Vec<String> = a
        .diagnostics
        .iter()
        .filter(|d| d.message == "`Post` has no field named `author`")
        .flat_map(|d| d.notes.clone())
        .collect();
    assert_eq!(notes, ["did you mean `author_id`?"]);
}

#[test]
fn a_comparison_in_a_condition_reports_where_it_was_written() {
    let src = main_with("    q = session.query(Post).where(Post.text == 3)\n");
    assert_eq!(
        errors_at(&src),
        [(
            "can't use `==` on `Field[Post, str]` and `int`".to_string(),
            "==".to_string()
        )]
    );
}

#[test]
fn load_takes_a_relationship() {
    let src = main_with("    q = session.query(Post).load(Post.text)\n");
    assert_eq!(
        errors(&src),
        ["`load` takes a relationship of the query's model, as in `load(Post.author)`"]
    );
}

#[test]
fn a_query_update_checks_the_columns_it_sets() {
    let src = main_with("    n = session.query(Post).update(text=3)\n");
    assert_eq!(
        errors_at(&src),
        [("expected `str`, found `int`".to_string(), "3".to_string())]
    );
    let src = main_with("    n = session.query(Post).update(id=post.id)\n");
    assert_eq!(errors(&src), ["a row's `id` can't be changed"]);
}

#[test]
fn a_count_leaves_the_order_out() {
    let (_, rust) = analyzed(&main_with("    n = session.query(Post).count()\n"));
    let count = rust
        .split("fn f_count(")
        .nth(1)
        .and_then(|f| f.split("v_q:").next())
        .unwrap_or("");
    assert!(
        count.contains("r_OrderTerm>::from_vec(::std::vec![])"),
        "{count}"
    );
}
