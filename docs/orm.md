# ORM: a SQLAlchemy-Style Query Layer

Status: design sketch. Models, Sessions and Writes were built in OURO-24 (see "ORM models and writes" in `decisions.md` and JC-035) and queries in OURO-25 (see "ORM queries" and JC-036); relationship loading in OURO-26 (see "ORM relationship loading" in `decisions.md` and JC-037); sessions in web forms in OURO-28 (JC-038); `.map` for web listings in OURO-29 (JC-039). Syntax elsewhere is provisional.

The chirp example is built as `examples/chirp` (OURO-37).

Built differs from the sketch below in these ways:

- `connect(path)` opens SQLite and `create_tables(db)` creates the tables; both are plain `orm` functions, and `orm.session` does not exist yet. Use `with transaction(db) as session:`.
- A relationship `author: User` is the record field `author_id: UserId` today.
- `id: UserId` declares `UserId` as `record UserId(int)`; read the number with `.value`.
- Field defaults may be any expression typed against the field, not only constants.
- A model doesn't implement `Json`.

Queries (OURO-25) differ from the sketch below in these ways:

- Placeholders are plain `?`, in order of appearance.
- A join alias is `<table>_<field>` per hop (`posts_author`, and `posts_author_team` for two hops). The join is a LEFT JOIN when any hop is optional.
- `select` must come last in a chain.
- A query's `update` and `delete` run as `WHERE id IN (SELECT ...)` and return an `int`.
- The formatter splits `session` and `.query(Post)` onto separate lines in a multi-line chain; the examples below are not rewritten.

Relationship loading (OURO-26) differs from the sketch below in these ways:

- `.load` takes one or more relationship paths. A plain column is an error, and `.load` after `select` is an error.
- `session.add` and `session.update` return rows with nothing loaded; `update` does not keep the loads.
- Values from record fields, dicts and globals count as having nothing loaded.
- The group `load=` of web forms is built (OURO-28): it takes dependency parameters, then the id last (OURO-32; it was `(Session, id)`), and counts toward the not-loaded check of details and actions.
- Web forms get their `Session` from the ordinary `orm.session` dependency (OURO-32, JC-042 onward), listed as `dependencies=[db_url, orm.database, orm.session]`. This replaced the built-in by-type rule and `Router(database=...)` (JC-038). `orm.database` doesn't lend yet.
- When a call needs both `post.author` and `post.author.team`, only the first missing step is reported.
- The error reads "`post.author` isn't loaded" (it names the expression, with backticks), with labels for the read and for the query the value came from; see `tests/fixtures/orm/fail/load_across_modules.stderr`.
- Loaded relationships live in hidden slots; equality and printing ignore them.

This is the query layer that `web-forms.md` deferred. It fills in the DAO bodies and `Query[T]`. It's modeled on how Phil uses SQLAlchemy: `session.query(Model)`, models named in capitals, optional filters added one by one, `lazy="raise"` on, and relationships eager-loaded explicitly.

## Goals

- **Everything runs as SQL.** Every query becomes one SQL statement. Nothing is loaded and then filtered in memory.
- **The SQL is made at compile time.** A query's conditions are translated to SQL with `?` placeholders when the program compiles. At runtime the pieces are only joined together and given their values. There is no operator overloading and no expression objects.
- **No lazy loading.** A relationship is loaded only when the query asks for it. Reading one that wasn't loaded is a compile error.
- **Mistakes are compile errors.** A misspelled column, a comparison between the wrong types, an operation that has no SQL form, or a missing load is reported when the program compiles.

## Models

`model` is a library form, like the forms in `web-forms.md`.

```python
from orm import model

model User(table="users"):
    id: UserId
    handle: str
    name: str
    bio: str = ""
    joined_at: DateTime = now()

model Post(table="posts"):
    id: PostId
    author: User
    text: str
    reply_to: PostId | None = None
    posted_at: DateTime = now()
    like_count: int = 0
    reply_count: int = 0
```

- **`id: PostId` declares the id type.** `PostId` and `UserId` are different types, so one can't be passed where the other is expected. Every model has an `id`, and the database assigns it.
- **A field typed as another model is a relationship.** `author: User` is stored as an `author_id` column with a foreign key to `users.id`. The model gets both names: `post.author_id` (a `UserId`) is always there, and `post.author` (a `User`) exists only when it was loaded (see [Loading relationships](#loading-relationships)).
- **An optional relationship** (`editor: User | None`) is a nullable foreign key.
- **Defaults** are filled in on insert.
- **There are no collection relationships** (`user.posts`). Write the query instead: `session.query(Post).where(Post.author_id == user.id)`.

Field types and their columns:

| Ouro type | SQLite column |
|---|---|
| `int`, ids, `bool` | `INTEGER` |
| `float` | `REAL` |
| `str`, `DateTime`, `Date`, enums | `TEXT` |
| another model | `INTEGER` with a foreign key, named `<field>_id` |
| `T \| None` | the same column, nullable |

Models are not API types. A model doesn't implement `Json`, so it can't be a field of an API record (see `json.md`).

## Sessions

`Session` is the database handle. In a web app it's a request-scoped dependency that `orm` provides (`orm.session`, see `serve.md`): every request gets one, and it runs in a single transaction. The transaction commits when the request succeeds and rolls back when it raises. App code never calls `commit()`.

```python
detail posts(post, session: Session, me: Me) -> PostSchema:
```

The transaction is `orm.transaction`, a lending function (`-> Session lends`, see "Lending and cleanup" in `decisions.md`). The web dependency passes it through, and a script or test uses it directly:

```python
def seed(db: Database) -> None:
    with transaction(db) as session:
        _ = session.add(User, handle="alice", name="Alice")
```

The rule is the same everywhere: the transaction commits when the `with` block (or the request) ends normally and rolls back when it raises.

## Queries

A query starts with `session.query(Model)`. Each call returns a new `Query[T]`, and nothing runs until a method from the [running](#running-a-query) table is called.

```python
def recent_by(session: Session, author: UserId) -> list[Post]:
    return (
        session.query(Post)
        .where(Post.author_id == author)
        .order_by(Post.posted_at.desc)
        .limit(20)
        .all()
    )
```
```sql
SELECT posts.id, posts.author_id, posts.text, posts.reply_to, posts.posted_at, posts.like_count, posts.reply_count
FROM posts
WHERE posts.author_id = ?1
ORDER BY posts.posted_at DESC
LIMIT 20
```

### Building a query

| Method | Effect |
|---|---|
| `.where(cond)` | Adds `AND cond`. Call it as many times as needed. |
| `.order_by(Col, Col.desc, ...)` | Sets the order. |
| `.limit(n)`, `.offset(n)` | Paging. |
| `.load(Post.author)` | Loads a relationship with a `JOIN`. See below. |
| `.select(Follow.followee_id)` | Returns one column instead of the model: a `Query[UserId]`. |
| `.map(f)` | Returns a hidden `MappedQuery[T, U]` with no methods. Only a web listing can use it: it pages the query in SQL, then applies `f` to each row. |

### Running a query

| Method | Returns |
|---|---|
| `.all()` | `list[T]` |
| `.first()` | `T \| None` |
| `.count()` | `int` |
| `.exists()` | `bool` |
| `.update(field=value, ...)` | `int`, the number of rows changed. One `UPDATE` statement. |
| `.delete()` | `int`, the number of rows deleted. One `DELETE` statement. |

There's no `.one()`. Use `.first()` and raise your own error, so the error the caller sees is one you chose (`PostNotFound`, not a generic one).

### Conditions

The argument to `.where` is an ordinary `bool` expression in which `Post.text` means "the `text` column". The compiler type-checks it like any other expression and translates it to SQL. `Post.text` means a column only inside query methods (and in the `sort` and `search` settings of web forms). Anywhere else it's a compile error.

What a condition can contain:

- columns: `Post.text`, `Post.author_id`
- columns through a relationship: `Post.author.handle` (adds a `JOIN` for the filter; it doesn't load `author`)
- literals and any Ouro value in scope, which become placeholders
- `==`, `!=`, `<`, `<=`, `>`, `>=`, `and`, `or`, `not`, `+`, `-`, `*`
- `is None`, `is not None`
- `x in some_list` and `x in some_query` (a query from `.select(...)` becomes a subquery)
- `str` methods `.contains`, `.startswith`, `.endswith`, `.lower()`, and `len`

Anything else, such as calling your own function on a column, is a compile error: `can't run is_recent(...) in the database`. A part of the condition that doesn't use any column, like `len(name) > 3`, is ordinary Ouro and is worked out before the query is sent.

### Optional filters

In Python you'd write:

```python
q = select(Post)
if author is not None:
    q = q.where(Post.author_id == author)
```

Ouro has no reassignment, so the condition goes inside the `where`:

```python
return (
    session.query(Post)
    .where(author is None or Post.author_id == author)
    .where(hashtag is None or Post.text.contains("#" + hashtag))
)
```

`author is None` doesn't use a column, so it's checked when the query is built. If it's true, the whole clause is left out. If it's false, only `posts.author_id = ?` is added. The SQL is the same as the Python version's. On the right of `or`, `author` is narrowed to `UserId`, as everywhere else in Ouro.

### Subqueries

```python
following = session.query(Follow).where(Follow.follower_id == me).select(Follow.followee_id)
return session.query(Post).where(Post.author_id in following or Post.author_id == me)
```
```sql
SELECT ... FROM posts
WHERE posts.author_id IN (SELECT follows.followee_id FROM follows WHERE follows.follower_id = ?1)
   OR posts.author_id = ?1
```

`following` is a `Query[UserId]` that never runs on its own. It's written into the outer query.

## Loading relationships

A relationship is loaded only when the query says so. `.load` is SQLAlchemy's `joinedload`:

```python
session.query(Post).load(Post.author).where(Post.id == id).first()
```
```sql
SELECT posts.id, posts.author_id, ..., users.id, users.handle, users.name, users.bio, users.joined_at
FROM posts
JOIN users ON users.id = posts.author_id
WHERE posts.id = ?1
```

- An optional relationship is loaded with a `LEFT JOIN`, and the field is `User | None`.
- `.load(Post.author.team)` loads through more than one level.
- A model with two relationships to the same table, such as `Follow` (follower and followee), gets table aliases automatically. Filters say which one through the path: `Follow.follower.handle`.

### Not loaded is a compile error

Function signatures stay plain: a function takes a `Post`, not a "post with its author". The compiler works out the rest:

1. Each query knows which relationships it loads.
2. Each function knows which relationships it reads from each parameter, including through the functions it calls. `post_item` reads `post.author`, because it calls `author(post.author)`.
3. At every call, the compiler checks that the value passed in has those relationships loaded.

```python
# transformers.ouro
def post_item(post: Post) -> PostItemSchema:
    return PostItemSchema(id=post.id, author=author(post.author), ...)

# dao.ouro
def replies(session: Session, post: PostId) -> Query[Post]:
    return session.query(Post).where(Post.reply_to == post)    # forgot .load(Post.author)

# posts.ouro
return dao.replies(session, query.post).map(transformers.post_item)
```
```
error: post.author isn't loaded
  transformers.ouro:2   post_item reads post.author
  posts.ouro:12         these posts come from dao.replies (dao.ouro:6)
  help: add .load(Post.author) to that query
```

This follows values through bindings, lists and list methods, record fields, function returns, and the group `load=` of web forms. When two branches produce a value with different loads, only the relationships both load count. When the compiler can't tell which function will be called (a function value chosen at runtime), it assumes the call reads every relationship the function's parameter type could reach.

## Writes

Models are immutable records, so writes return new values.

```python
post = session.add(Post, author_id=me, text=text, reply_to=None)
post = session.update(post, text="edited")
session.delete(post)
```

| Method | Does | Returns |
|---|---|---|
| `session.add(Model, field=value, ...)` | `INSERT ... RETURNING *` | the new row, nothing loaded |
| `session.update(row, field=value, ...)` | `UPDATE ... WHERE id = ?` | the changed row, with the same loads, except a changed `<rel>_id` drops that relationship |
| `session.delete(row)` | `DELETE ... WHERE id = ?` | `None` |

`add` takes the fields as keywords. The compiler checks that every field without a default is given and that `id` isn't. Relationships are set by id (`author_id=`).

For changes to many rows, or changes based on the current value, use `.update` and `.delete` on a query. They run as one statement:

```python
session.query(Post).where(Post.id == post.id).update(like_count=Post.like_count + 1)
```
```sql
UPDATE posts SET like_count = posts.like_count + 1 WHERE posts.id = ?1
```

## How it fits web forms

- A DAO list function returns an unrun `Query[T]`. The `listing` form adds the request's filters, sort, search and paging, runs it, then maps the transformer over the rows. That's how the endpoint returns one page while the function is written as if it returned the whole list.
- `sort` and `search` name columns in the same way as queries: `sort=[Post.posted_at.desc]`, `search=[Post.text, Post.author.handle]`. A column reached through a relationship adds a `JOIN`.
- The tiebreak is always the model's `id`.
- The group's `load=dao.get_post` decides what's loaded on the object that details and actions receive.

## Full example: chirp DAO

The models and DAO for the chirp app in `web-forms.md`, which has the schemas, transformers and forms.

### `chirp/models.ouro`

```python
from orm import model

model User(table="users"):
    id: UserId
    handle: str
    name: str
    bio: str = ""
    joined_at: DateTime = now()

model Post(table="posts"):
    id: PostId
    author: User
    text: str
    reply_to: PostId | None = None
    posted_at: DateTime = now()
    like_count: int = 0
    reply_count: int = 0

model Follow(table="follows"):
    id: FollowId
    follower: User
    followee: User

model Like(table="likes"):
    id: LikeId
    user: User
    post: Post
```

### `chirp/dao.ouro`

```python
from orm import Session, Query
from chirp.models import User, Post, Follow, Like, UserId, PostId
from chirp.schemas import PostNotFound, UserNotFound


def get_post(session: Session, id: PostId) -> Post raises PostNotFound:
    post = session.query(Post).load(Post.author).where(Post.id == id).first()
    if post is None:
        raise PostNotFound(id=id)
    return post


def get_user(session: Session, id: UserId) -> User raises UserNotFound:
    user = session.query(User).where(User.id == id).first()
    if user is None:
        raise UserNotFound(id=id)
    return user


def posts(session: Session) -> Query[Post]:
    # Filtering by author, text, date or replies comes from the listing's filters= (web-forms.md).
    return session.query(Post).load(Post.author)


def timeline(session: Session, me: UserId) -> Query[Post]:
    following = session.query(Follow).where(Follow.follower_id == me).select(Follow.followee_id)
    return (
        session.query(Post)
        .load(Post.author)
        .where(Post.author_id in following or Post.author_id == me)
    )


def replies(session: Session, post: PostId) -> Query[Post]:
    return session.query(Post).load(Post.author).where(Post.reply_to == post)


def users(session: Session, followers_of: UserId | None, following_of: UserId | None) -> Query[User]:
    return (
        session.query(User)
        .where(followers_of is None or User.id in (
            session.query(Follow).where(Follow.followee_id == followers_of).select(Follow.follower_id)
        ))
        .where(following_of is None or User.id in (
            session.query(Follow).where(Follow.follower_id == following_of).select(Follow.followee_id)
        ))
    )


def has_liked(session: Session, user: UserId, post: PostId) -> bool:
    return session.query(Like).where(Like.user_id == user and Like.post_id == post).exists()


def is_following(session: Session, follower: UserId, followee: UserId) -> bool:
    return session.query(Follow).where(Follow.follower_id == follower and Follow.followee_id == followee).exists()


def follower_count(session: Session, user: UserId) -> int:
    return session.query(Follow).where(Follow.followee_id == user).count()


def following_count(session: Session, user: UserId) -> int:
    return session.query(Follow).where(Follow.follower_id == user).count()


def create_post(session: Session, author: UserId, text: str, reply_to: PostId | None) -> Post:
    if reply_to is not None:
        _ = session.query(Post).where(Post.id == reply_to).update(reply_count=Post.reply_count + 1)
    return session.add(Post, author_id=author, text=text, reply_to=reply_to)


def delete_post(session: Session, post: Post) -> None:
    session.delete(post)


def like(session: Session, user: UserId, post: Post) -> None:
    _ = session.add(Like, user_id=user, post_id=post.id)
    _ = session.query(Post).where(Post.id == post.id).update(like_count=Post.like_count + 1)


def unlike(session: Session, user: UserId, post: Post) -> None:
    _ = session.query(Like).where(Like.user_id == user and Like.post_id == post.id).delete()
    _ = session.query(Post).where(Post.id == post.id).update(like_count=Post.like_count - 1)


def follow(session: Session, follower: UserId, followee: User) -> None:
    _ = session.add(Follow, follower_id=follower, followee_id=followee.id)


def unfollow(session: Session, follower: UserId, followee: User) -> None:
    _ = session.query(Follow).where(Follow.follower_id == follower and Follow.followee_id == followee.id).delete()
```

Every function that returns posts loads `Post.author`, because the transformers read it. If one didn't, the error would point at the listing that passes its posts to `transformers.post_item`.

`get_user` loads nothing, and the users transformers don't read any relationships.

## Compile-time checks

- **Unknown columns or models:** `Post.txt`, `session.query(Pots)`.
- **Type mismatches in conditions:** `Post.author_id == post_id` (a `UserId` against a `PostId`).
- **Conditions with no SQL form:** calling your own function on a column, or a method not in the list above.
- **A column used outside a query:** `x = Post.text` in ordinary code.
- **Reading a relationship that wasn't loaded,** reported where the value comes from and where it's read.
- **`session.add` missing a required field,** or passing `id`.

## Deferred

- **Migrations.** For now a dev command creates the tables from the models.
- **Databases other than SQLite.**
- **Collection loads** (SQLAlchemy's `selectinload`, `user.posts`). Write the query for now.
- **Self-joins without a relationship path** (SQLAlchemy's `aliased`).
- **Aggregates and `GROUP BY`** beyond `.count()`.
- **Unique constraints and indexes** on models. Chirp's likes and follows should be unique per pair.
- **Raw SQL.**
- **Sessions outside web requests,** such as in scripts.

## Assumed language additions

- Library-defined forms (`model`), as in `web-forms.md`.
- `DateTime` and `now()`.
- `str.contains`, `str.startswith`, `str.endswith`, `str.lower`.
- Method chains across lines inside parentheses.
- Narrowing on the right side of `or` (`x is None or f(x)`), if Ouro doesn't do it already.

## Alternatives considered

- **Supabase-style tables on the database handle** (`db.posts.where(...)`). Rejected in favour of `session.query(Post)` with capitalized model names, as in SQLAlchemy.
- **Lambdas** (`.where(fn(p) => p.author_id == me)`). They compile to the same SQL, but `.where(Post.author_id == me)` reads like SQLAlchemy and needs no extra syntax.
- **Column expression objects** (`Post.author_id.eq(me).and_(...)`). These would build the SQL at runtime like SQLAlchemy does, but without operator overloading they become a second mini-language, and anything they can't express is only caught by the lack of a method.
- **Rebinding `q = q.where(...)`.** This would match the Python habit exactly, but it reopens Ouro's no-reassignment rule. The `x is None or ...` form gives the same SQL.
- **Lazy loading.** Rejected: it hides queries behind field access, causes N+1 queries, and fails at runtime.
- **Always joining relationships.** Rejected: each query should choose its loads, like `joinedload`.
- **Loads in the type** (`Post with author`). Rejected: it puts load lists in every signature. The compiler infers them instead.
- **Ids only, with tuples from joins** (`-> (Post, User)`). Rejected: it puts join plumbing in every DAO and transformer.
