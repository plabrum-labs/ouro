use super::orm::*;

fn db_with_tables() -> i64 {
    let db = try_connect(":memory:").unwrap();
    try_exec_db(
        db,
        "CREATE TABLE author (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        &[],
    )
    .unwrap();
    try_exec_db(
        db,
        "CREATE TABLE post (id INTEGER PRIMARY KEY, title TEXT NOT NULL, \
         author_id INTEGER NOT NULL REFERENCES author(id))",
        &[],
    )
    .unwrap();
    db
}

fn insert_author(s: i64, name: &str) -> Vec<Value> {
    try_insert_returning(
        s,
        "INSERT INTO author (name) VALUES (?1) RETURNING id, name",
        &[Value::Text(name.to_string())],
    )
    .unwrap()
}

#[test]
fn insert_returning_commit_and_rollback() {
    let db = db_with_tables();
    let s = try_begin(db).unwrap();
    let row = insert_author(s, "Ann");
    assert_eq!(row, vec![Value::Int(1), Value::Text("Ann".into())]);
    try_commit(s).unwrap();

    let s = try_begin(db).unwrap();
    insert_author(s, "Bob");
    try_rollback(s).unwrap();

    let s = try_begin(db).unwrap();
    let row = try_insert_returning(s, "SELECT count(*) FROM author", &[]).unwrap();
    assert_eq!(row, vec![Value::Int(1)]);
    try_rollback(s).unwrap();
    assert!(try_commit(s).is_err(), "session is over");
}

#[test]
fn update_and_delete() {
    let db = db_with_tables();
    let s = try_begin(db).unwrap();
    insert_author(s, "Ann");
    let n = try_exec(
        s,
        "UPDATE author SET name = ?1 WHERE id = ?2",
        &[Value::Text("Anna".into()), Value::Int(1)],
    )
    .unwrap();
    assert_eq!(n, 1);
    let row = try_insert_returning(
        s,
        "UPDATE author SET name = ?1 WHERE id = 1 RETURNING name",
        &[Value::Null],
    );
    assert!(row.is_err(), "NOT NULL violated");
    assert_eq!(
        try_exec(s, "DELETE FROM author WHERE id = 1", &[]).unwrap(),
        1
    );
    assert_eq!(
        try_exec(s, "DELETE FROM author WHERE id = 1", &[]).unwrap(),
        0
    );
    let e = try_exec_one(s, "DELETE FROM author WHERE id = 1", &[]).unwrap_err();
    assert_eq!(e, "row no longer exists");
    try_rollback(s).unwrap();
}

#[test]
fn foreign_key_violation() {
    let db = db_with_tables();
    let s = try_begin(db).unwrap();
    let e = try_exec(
        s,
        "INSERT INTO post (title, author_id) VALUES ('t', 99)",
        &[],
    )
    .unwrap_err();
    assert!(e.contains("FOREIGN KEY"), "{e}");
    try_rollback(s).unwrap();
}

#[test]
fn nested_begin_is_an_error() {
    let db = db_with_tables();
    let s = try_begin(db).unwrap();
    let e = try_begin(db).unwrap_err();
    assert!(e.contains("already open"), "{e}");
    try_commit(s).unwrap();
    // After the session ends a new one may start.
    try_rollback(try_begin(db).unwrap()).unwrap();
}

#[test]
fn bad_handles() {
    assert!(try_begin(12345).is_err());
    assert!(try_exec(12345, "SELECT 1", &[]).is_err());
}

fn author_count(db: i64) -> i64 {
    let s = try_begin(db).unwrap();
    let rows = try_query_values(s, "SELECT COUNT(*) FROM author", &[]).unwrap();
    try_commit(s).unwrap();
    int(rows[0][0].clone())
}

#[test]
fn request_commits_below_400() {
    let db = db_with_tables();
    for status in [200, 399] {
        let s = try_request_begin(Some(db)).unwrap();
        insert_author(s, "Ann");
        try_request_end(s, status).unwrap();
    }
    assert_eq!(author_count(db), 2);
}

#[test]
fn request_rolls_back_from_400() {
    let db = db_with_tables();
    for status in [400, 404, 422, 500] {
        let s = try_request_begin(Some(db)).unwrap();
        insert_author(s, "Ann");
        try_request_end(s, status).unwrap();
    }
    assert_eq!(author_count(db), 0);
}

#[test]
fn request_without_database_errors() {
    let e = try_request_begin(None).unwrap_err();
    assert_eq!(
        e,
        "this endpoint uses a session, but the Router has no database"
    );
}

#[test]
fn request_begin_twice_errors() {
    let db = db_with_tables();
    let s = try_request_begin(Some(db)).unwrap();
    assert!(try_request_begin(Some(db)).is_err());
    try_request_end(s, 200).unwrap();
}
