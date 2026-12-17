use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{analyze_project, ProjectSpec, SourceMap};

const HEAD: &str = "from orm import Session, add, load, model, query, update, where\n\n\n";

const USER: &str =
    "model User(table=\"users\"):\n    id: UserId\n    handle: str\n    bio: str = \"\"\n\n\n";

const POST: &str = "model Post(table=\"posts\"):\n    id: PostId\n    author: User\n    text: str\n    reply_to: PostId | None = None\n\n\n";

fn analyzed(src: &str) -> (Vec<String>, String) {
    let main = PathBuf::from("/proj/main.ouro");
    let texts = HashMap::from([(main.clone(), format!("{HEAD}{src}"))]);
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| texts.get(p).cloned().ok_or_else(|| "missing".to_string());
    let mut map = SourceMap::new();
    let a = analyze_project(&mut map, &spec, &read);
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
    let main = PathBuf::from("/proj/main.ouro");
    let text = format!("{HEAD}{src}");
    let texts = HashMap::from([(main.clone(), text.clone())]);
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| texts.get(p).cloned().ok_or_else(|| "missing".to_string());
    let mut map = SourceMap::new();
    let a = analyze_project(&mut map, &spec, &read);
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
fn add_checks_its_fields_like_the_records_constructor() {
    let missing = main_with("    a = session.add(User, bio=\"hi\")\n");
    assert_eq!(errors(&missing), ["missing field `handle` in `User(...)`"]);
    let relation = main_with("    b = session.add(Post, author=user, text=\"x\")\n");
    assert_eq!(errors(&relation), ["`Post` has no field named `author`"]);
}

#[test]
fn update_checks_the_fields_it_changes() {
    let src = main_with("    u = session.update(user, handle=1)\n");
    assert_eq!(errors(&src), ["expected `str`, found `int`"]);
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
fn create_tables_creates_each_models_table() {
    let (_, rust) = analyzed(&main_with("    pass\n"));
    assert!(rust.contains("\"CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, handle TEXT NOT NULL, bio TEXT NOT NULL)\""), "{rust}");
    assert!(rust.contains("\"CREATE TABLE IF NOT EXISTS posts (id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL REFERENCES users(id), text TEXT NOT NULL, reply_to INTEGER REFERENCES posts(id))\""), "{rust}");
}

#[test]
fn methods_that_can_trap_take_the_callers_location() {
    let (_, rust) = analyzed(&main_with("    u = session.add(User, handle=\"a\")\n"));
    assert!(
        rust.contains("v_session.clone(), &::ouro_rt::Loc { file: __FILE, line: 18, col: 9 })"),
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
fn query_takes_a_model() {
    let src = main_with("    q = session.query(user)\n");
    assert_eq!(
        errors(&src),
        ["`query` takes a model, as in `session.query(Post)`"]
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
fn a_condition_cant_read_a_related_rows_column() {
    let src = main_with("    q = session.query(Post).where(Post.author.handle == \"a\")\n");
    assert_eq!(
        errors(&src),
        ["a condition can't read a related row's column yet; compare the id, as in `Post.author_id == user.id`"]
    );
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
