use super::orm::*;
use super::orm_query::*;
use crate::Func;

/// Rows as `(id, title, author_id)` after decoding.
type Post = (i64, String, Option<i64>);

fn decode(row: &mut Row, _: &Loads) -> Post {
    let id = int(row.take());
    let title = text(row.take());
    let a = row.take();
    (id, title, if is_null(&a) { None } else { Some(int(a)) })
}

fn titles(ps: Vec<Post>) -> Vec<String> {
    ps.into_iter().map(|p| p.1).collect()
}

fn setup() -> i64 {
    let db = try_connect(":memory:").unwrap();
    for ddl in [
        "CREATE TABLE author (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "CREATE TABLE post (id INTEGER PRIMARY KEY, title TEXT NOT NULL, \
         author_id INTEGER REFERENCES author(id), likes INTEGER NOT NULL DEFAULT 0)",
        "INSERT INTO author (name) VALUES ('ann'), ('bob')",
        "INSERT INTO post (title, author_id) VALUES ('a1', 1), ('a2', 1), ('b1', 2), ('orphan', NULL)",
    ] {
        try_exec_db(db, ddl, &[]).unwrap();
    }
    try_begin(db).unwrap()
}

fn posts(s: i64) -> Query<Post> {
    Query::new(s, "post", &["id", "title", "author_id"])
}

fn posts_p(s: i64) -> Query<P> {
    Query::new(s, "post", &["id", "title", "author_id"])
}

fn col(name: &str) -> Frag {
    Frag::new(name)
}

fn eq_int(c: &str, n: i64) -> Frag {
    Frag::binary(col(c), "=", Frag::value(Value::Int(n)))
}

#[test]
fn where_with_params() {
    let s = setup();
    let q = posts(s)
        .where_(eq_int("post.author_id", 1))
        .where_(Frag::binary(
            col("post.title"),
            "!=",
            Frag::value(Value::Text("a2".into())),
        ));
    assert_eq!(titles(q.try_all(decode).unwrap()), ["a1"]);
    assert!(format!("{q:?}").contains("WHERE ((post.author_id = ?)) AND ((post.title != ?))"));
}

#[test]
fn inner_and_left_join_dedup() {
    let s = setup();
    let on = "author.id = post.author_id";
    let q = posts(s)
        .join(false, "author", "author", on)
        .join(false, "author", "author", on)
        .where_(Frag::binary(
            col("author.name"),
            "=",
            Frag::value(Value::Text("bob".into())),
        ));
    assert_eq!(titles(q.try_all(decode).unwrap()), ["b1"]);
    assert_eq!(format!("{q:?}").matches("JOIN").count(), 1);
    let all = posts(s).join(true, "author", "author", on);
    assert_eq!(all.try_count().unwrap(), 4);
    assert_eq!(
        posts(s)
            .join(false, "author", "author", on)
            .try_count()
            .unwrap(),
        3
    );
}

#[test]
fn order_replaces_and_limit_offset() {
    let s = setup();
    let q = posts(s)
        .order_by(vec![col("post.title")])
        .order_by(vec![Frag::new("post.title DESC")]);
    assert_eq!(
        titles(q.try_all(decode).unwrap()),
        ["orphan", "b1", "a2", "a1"]
    );
    let page = q.clone().try_limit(2).unwrap().try_offset(1).unwrap();
    assert_eq!(titles(page.try_all(decode).unwrap()), ["b1", "a2"]);
    let only_offset = q.try_offset(3).unwrap();
    assert_eq!(titles(only_offset.try_all(decode).unwrap()), ["a1"]);
}

#[test]
fn first_count_exists() {
    let s = setup();
    let q = posts(s)
        .order_by(vec![col("post.id")])
        .try_offset(1)
        .unwrap();
    assert_eq!(q.try_first(decode).unwrap().unwrap().1, "a2");
    assert_eq!(q.try_count().unwrap(), 3);
    let limited = q.try_limit(2).unwrap();
    assert_eq!(limited.try_count().unwrap(), 2);
    assert!(limited.try_exists().unwrap());
    let none = posts(s).where_(eq_int("post.id", 99));
    assert!(!none.try_exists().unwrap());
    assert!(none.try_first(decode).unwrap().is_none());
}

#[test]
fn select_and_subquery_in() {
    let s = setup();
    let bobs = posts(s)
        .where_(eq_int("post.author_id", 2))
        .select::<i64>(col("post.id"));
    assert_eq!(bobs.try_all(|r, _| int(r.take())).unwrap(), [3]);
    let q = posts(s)
        .where_(Frag::in_query(col("post.id"), &bobs, false))
        .where_(Frag::in_query(col("post.author_id"), &bobs, true));
    assert_eq!(titles(q.try_all(decode).unwrap()), ["b1"]);
    let q = posts(s).where_(Frag::in_query(col("post.id"), &bobs, false));
    assert_eq!(titles(q.try_all(decode).unwrap()), ["b1"]);
}

#[test]
fn in_list_and_empty() {
    let s = setup();
    let ids = vec![Value::Int(1), Value::Int(4)];
    let q = posts(s).where_(Frag::in_list(col("post.id"), ids, false));
    assert_eq!(titles(q.try_all(decode).unwrap()), ["a1", "orphan"]);
    let none = posts(s).where_(Frag::in_list(col("post.id"), vec![], false));
    assert_eq!(none.try_count().unwrap(), 0);
    let all = posts(s).where_(Frag::in_list(col("post.id"), vec![], true));
    assert_eq!(all.try_count().unwrap(), 4);
}

#[test]
fn update_with_column_value() {
    let s = setup();
    let q = posts(s)
        .where_(eq_int("post.author_id", 1))
        .order_by(vec![col("post.id")]);
    let bump = Frag::binary(col("post.likes"), "+", Frag::value(Value::Int(5)));
    assert_eq!(q.try_update(vec![("likes", bump)]).unwrap(), 2);
    let rows = try_query_values(s, "SELECT likes FROM post ORDER BY id", &[]).unwrap();
    let likes: Vec<i64> = rows.into_iter().map(|r| int(r[0].clone())).collect();
    assert_eq!(likes, [5, 5, 0, 0]);
    // With a limit, only the first row changes.
    let one = q.try_limit(1).unwrap();
    assert_eq!(
        one.try_update(vec![("likes", Frag::value(Value::Int(9)))])
            .unwrap(),
        1
    );
}

#[test]
fn delete_with_join() {
    let s = setup();
    let on = "author.id = post.author_id";
    let q = posts(s)
        .join(false, "author", "author", on)
        .where_(Frag::binary(
            col("author.name"),
            "=",
            Frag::value(Value::Text("ann".into())),
        ));
    assert_eq!(q.try_delete().unwrap(), 2);
    assert_eq!(posts(s).try_count().unwrap(), 2);
}

#[test]
fn negative_limit_and_offset() {
    let s = setup();
    let e = posts(s).try_limit(-1).err().unwrap();
    assert_eq!(e, "limit must not be negative, got -1");
    let e = posts(s).try_offset(-3).err().unwrap();
    assert!(e.contains("offset must not be negative"), "{e}");
}

#[test]
fn clone_eq_and_bad_sql() {
    let s = setup();
    let q = posts(s).where_(eq_int("post.id", 1));
    assert_eq!(q.clone(), q);
    let bad = posts(s).where_(col("nope"));
    assert!(bad.try_count().unwrap_err().contains("database error"));
}

#[test]
fn text_tests() {
    let s = setup();
    let t = |f: fn(Frag, Frag) -> Frag, arg: &str| {
        let q = posts(s).where_(f(col("post.title"), Frag::value(Value::Text(arg.into()))));
        titles(q.try_all(decode).unwrap())
    };
    assert_eq!(t(Frag::contains, "rph"), ["orphan"]);
    assert_eq!(t(Frag::contains, "").len(), 4);
    assert_eq!(t(Frag::starts_with, "a"), ["a1", "a2"]);
    assert_eq!(t(Frag::starts_with, "").len(), 4);
    assert_eq!(t(Frag::ends_with, "1"), ["a1", "b1"]);
    assert_eq!(t(Frag::ends_with, "").len(), 4);
    assert!(t(Frag::ends_with, "longer than any title").is_empty());
}

// ----- loading ---------------------------------------------------------------

const AUTHOR: Hop = Hop {
    field: "author",
    order: 1,
    left: true,
    table: "author",
    alias: "post_author",
    on: "post_author.id = post.author_id",
    columns: &["id", "name"],
};

/// A post with its author loaded.
#[derive(Clone, Debug, PartialEq)]
struct P {
    title: String,
    author: Loaded<(i64, String)>,
}

fn decode_p(row: &mut Row, loads: &Loads) -> P {
    let _id = int(row.take());
    let title = text(row.take());
    let _author_id = row.take();
    let author = row.relation(loads, "author", |r, _| (int(r.take()), text(r.take())));
    P { title, author }
}

#[test]
fn load_sql_and_decode_with_null() {
    let s = setup();
    let q = posts_p(s).load(&[AUTHOR]).order_by(vec![col("post.id")]);
    let sql = format!("{q:?}");
    assert!(sql.contains(
        "SELECT post.id, post.title, post.author_id, post_author.id, post_author.name FROM post \
         LEFT JOIN author AS post_author ON post_author.id = post.author_id"
    ));
    let rows = q.try_all(decode_p).unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].author.get().1, "ann");
    assert_eq!(rows[2].author.get_opt().unwrap().1, "bob");
    assert!(rows[3].author.get_opt().is_none());
    // Without the load the slot stays empty and the query is unchanged.
    let plain = posts_p(s).try_all(decode_p).unwrap();
    assert!(plain[0].author.get_opt().is_none());
    assert_eq!(plain[0], rows[0]);
    // Count ignores the loaded columns.
    assert_eq!(q.try_count().unwrap(), 4);
}

#[test]
fn load_shares_join_with_where() {
    let s = setup();
    let q = posts_p(s)
        .join(true, "author", "post_author", AUTHOR.on)
        .where_(Frag::binary(
            col("post_author.name"),
            "=",
            Frag::value(Value::Text("bob".into())),
        ))
        .load(&[AUTHOR]);
    assert_eq!(format!("{q:?}").matches("JOIN").count(), 1);
    let rows = q.try_all(decode_p).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "b1");
    assert_eq!(rows[0].author.get().1, "bob");
    assert_eq!(q.try_first(decode_p).unwrap().unwrap().title, "b1");
}

#[test]
fn nested_load_order_and_decode() {
    let s = setup();
    try_exec(
        s,
        "CREATE TABLE team (id INTEGER PRIMARY KEY, label TEXT)",
        &[],
    )
    .unwrap();
    try_exec(s, "INSERT INTO team (label) VALUES ('red')", &[]).unwrap();
    try_exec(s, "ALTER TABLE author ADD COLUMN team_id INTEGER", &[]).unwrap();
    try_exec(s, "UPDATE author SET team_id = 1 WHERE id = 1", &[]).unwrap();
    let author = Hop {
        columns: &["id", "name", "team_id"],
        ..AUTHOR
    };
    let team = Hop {
        field: "team",
        order: 2,
        left: true,
        table: "team",
        alias: "post_author_team",
        on: "post_author_team.id = post_author.team_id",
        columns: &["id", "label"],
    };
    // A second, earlier-declared relationship on the post, loaded last.
    let editor = Hop {
        field: "editor",
        order: 0,
        alias: "post_editor",
        on: "post_editor.id = post.author_id",
        columns: &["id"],
        ..AUTHOR
    };
    type Out = (Loaded<i64>, Loaded<(i64, String, Loaded<(i64, String)>)>);
    let q: Query<Out> = Query::new(s, "post", &["id", "title", "author_id"])
        .load(&[author, team])
        .load(&[editor])
        .order_by(vec![col("post.id")]);
    let sql = format!("{q:?}");
    assert!(sql.contains(
        "post_editor.id, post_author.id, post_author.name, post_author.team_id, \
         post_author_team.id, post_author_team.label FROM post"
    ));
    let rows = q
        .try_all(|row, loads| {
            let _post = (row.take(), row.take(), row.take());
            let editor = row.relation(loads, "editor", |r, _| int(r.take()));
            let author = row.relation(loads, "author", |r, l| {
                let (id, name, _) = (int(r.take()), text(r.take()), r.take());
                let team = r.relation(l, "team", |r, _| (int(r.take()), text(r.take())));
                (id, name, team)
            });
            (editor, author)
        })
        .unwrap();
    assert_eq!(*rows[0].0.get(), 1);
    let (_, name, team) = rows[0].1.get();
    assert_eq!(name, "ann");
    assert_eq!(team.get().1, "red");
    // Bob has no team: the NULL team columns are skipped.
    assert!(rows[2].1.get().2.get_opt().is_none());
    // Orphan post: no editor, no author; both skipped, no misread.
    assert!(rows[3].0.get_opt().is_none() && rows[3].1.get_opt().is_none());
}

#[test]
fn inner_join_for_required_load() {
    let s = setup();
    let hop = Hop {
        left: false,
        ..AUTHOR
    };
    let q = posts_p(s).load(&[hop]);
    assert!(format!("{q:?}").contains(" JOIN author AS post_author"));
    assert!(!format!("{q:?}").contains("LEFT"));
    assert_eq!(q.try_all(decode_p).unwrap().len(), 3);
}

#[test]
#[should_panic(expected = "not loaded")]
fn get_on_empty_slot_panics() {
    Loaded::<i64>::empty().get();
}

#[test]
fn order_term_sql() {
    assert_eq!(
        Frag::order_term(col("post.title"), false).sql,
        "post.title ASC NULLS LAST"
    );
    assert_eq!(
        Frag::order_term(col("post.title"), true).sql,
        "post.title DESC NULLS LAST"
    );
}

#[test]
fn listing_order_with_and_without_own_orders() {
    let s = setup();
    let first = vec![Frag::order_term(col("post.author_id"), true)];
    let q = posts(s).listing_order(first.clone());
    // Descending with NULLs last, ties by id.
    assert_eq!(
        titles(q.try_all(decode).unwrap()),
        ["b1", "a1", "a2", "orphan"]
    );
    assert!(format!("{q:?}").contains("ORDER BY post.author_id DESC NULLS LAST, post.id ASC"));
    let own = posts(s)
        .order_by(vec![Frag::new("post.title DESC")])
        .listing_order(first);
    assert!(format!("{own:?}")
        .contains("ORDER BY post.author_id DESC NULLS LAST, post.title DESC, post.id ASC"));
    assert_eq!(
        titles(own.try_all(decode).unwrap()),
        ["b1", "a2", "a1", "orphan"]
    );
}

#[test]
fn page_overrides_and_total_ignores_paging() {
    let s = setup();
    let q = posts(s)
        .try_limit(1)
        .unwrap()
        .try_offset(3)
        .unwrap()
        .order_by(vec![Frag::new("post.title")]);
    assert_eq!(q.try_total().unwrap(), 4);
    let paged = q.listing_order(vec![]).page(2, 1);
    assert_eq!(titles(paged.try_all(decode).unwrap()), ["a2", "b1"]);
    assert_eq!(paged.try_total().unwrap(), 4);
    assert_eq!(paged.try_count().unwrap(), 2);
}

#[test]
fn mapped_clone_eq_show() {
    let s = setup();
    let f: Func<dyn Fn(i64) -> i64> = Func(std::rc::Rc::new(|x| x));
    let m = Mapped { query: posts(s), f };
    assert!(m == m.clone());
    let mut out = String::new();
    crate::show::Show::show(&m, &mut out);
    assert_eq!(out, "<query>");
    assert_eq!(format!("{m:?}"), "<query>");
}

fn tagged(s: i64) -> Query<Post> {
    for ddl in [
        "CREATE TABLE note (id INTEGER PRIMARY KEY, title TEXT NOT NULL, body TEXT)",
        "INSERT INTO note (title, body) VALUES \
         ('Rust tips', 'nothing'), ('misc', 'RUST and more'), ('RUSTY rust', 'rust'), \
         ('x', NULL), ('100% sure', 'a_b'), ('1000 sure', 'axb')",
    ] {
        try_exec(s, ddl, &[]).unwrap();
    }
    Query::new(s, "note", &["id", "title", "body"])
}

fn note_cols() -> Vec<Frag> {
    vec![col("note.title"), col("note.body")]
}

fn search_titles(q: Query<Post>, text: &str) -> Vec<String> {
    let (q, rank) = q.search(&note_cols(), text);
    titles(q.listing_order(vec![rank]).try_all(decode_note).unwrap())
}

fn decode_note(row: &mut Row, _: &Loads) -> Post {
    let id = int(row.take());
    let title = text(row.take());
    let _ = row.take();
    (id, title, None)
}

#[test]
fn search_hit_sql_and_params() {
    let f = Frag::search_hit(col("post.title"), "Ab");
    assert_eq!(f.sql, "COALESCE(instr(lower(post.title), lower(?)) > 0, 0)");
    assert_eq!(f.params, vec![Value::Text("Ab".into())]);
}

#[test]
fn search_ranks_more_columns_first_case_insensitively() {
    let s = setup();
    let q = tagged(s);
    assert_eq!(
        search_titles(q, "rust"),
        ["RUSTY rust", "Rust tips", "misc"]
    );
}

#[test]
fn search_null_column_does_not_match() {
    let s = setup();
    let q = tagged(s);
    // 'x' has a NULL body: only its title can hit. '1000 sure' hits on body.
    assert_eq!(search_titles(q.clone(), "x"), ["x", "1000 sure"]);
    assert!(search_titles(q, "zzz").is_empty());
}

#[test]
fn search_percent_and_underscore_are_literal() {
    let s = setup();
    let q = tagged(s);
    assert_eq!(search_titles(q.clone(), "0%"), ["100% sure"]);
    assert_eq!(search_titles(q, "a_b"), ["100% sure"]);
}

#[test]
fn search_total_counts_only_matches() {
    let s = setup();
    let (q, rank) = tagged(s).search(&note_cols(), "rust");
    let q = q.listing_order(vec![rank]).page(1, 0);
    assert_eq!(q.try_total().unwrap(), 3);
    assert_eq!(q.try_count().unwrap(), 1);
}

#[test]
fn search_with_join_and_other_where_orders_params() {
    let s = setup();
    let q = posts(s)
        .join(
            true,
            "author",
            "post_author",
            "post_author.id = post.author_id",
        )
        .where_(eq_int("post.id", 1).clone())
        .where_(Frag::binary(
            col("post.title"),
            "<>",
            Frag::value(Value::Text("zz".into())),
        ));
    let cols = [col("post.title"), col("post_author.name")];
    let (q, rank) = q.search(&cols, "A");
    let q = q.listing_order(vec![rank]);
    let r = q.try_all(decode).unwrap();
    // Post 1 ('a1' by 'ann') matches both columns.
    assert_eq!(titles(r), ["a1"]);
    let shown = format!("{q:?}");
    let marks = shown.matches("lower(?)").count();
    assert_eq!(marks, 4); // two in WHERE, two in ORDER BY
    assert_eq!(q.try_total().unwrap(), 1);
}

#[test]
fn search_without_columns_changes_nothing() {
    let s = setup();
    let (q, rank) = posts(s).search(&[], "a");
    assert_eq!(q, posts(s));
    let q = q.listing_order(vec![rank]);
    assert_eq!(
        titles(q.try_all(decode).unwrap()),
        ["a1", "a2", "b1", "orphan"]
    );
}
