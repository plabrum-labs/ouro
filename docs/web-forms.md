# Web Forms: a Library-Defined API

Status: partly built (OURO-9; sessions in forms, OURO-28, then dependencies, OURO-32: a `Session` parameter comes from `Router(..., dependencies=[db_url, orm.database, orm.session])`, one transaction per request, `load=` takes dependency parameters then the id). Syntax beyond what is built is provisional.

- Built: `group`, `detail`, `listing` and `action` with their checks (`load`, `available`, `disabled`, returned and raised errors), `handle`, `Router`, `Request` and `Response`, camelCase wire names, and listing paging (`limit`, `offset`, `total`, `has_more`), listings over a query (`session.query(M).map(f)`, paged with a SQL count and `LIMIT/OFFSET`), `sort=` with the request's `sorts` (OURO-29), `search=` with the request's `search` (OURO-30), and `filters=` with the request's `filters` (OURO-31). See the "Web forms" section of `decisions.md`, the guide, and `examples/notes_api`.
- Filters are built (OURO-31).
- The chirp example is built as `examples/chirp` (OURO-37).
- Built since: dependencies (OURO-32) and layered `guards=` with `Request.header()`/`bearer()` and per-endpoint error lists (OURO-33). Still to come: `serve()` and the test client (OURO-34, OURO-35).

This is the showcase for library-defined declarations (`design.md`, "Library-defined declarations"; `v1.md`, later candidates). A `web` library introduces four declaration keywords, `group`, `detail`, `listing` and `action`. Schemas aren't a form: they're records that implement `Json` (see `json.md`). The forms let a JSON API be written the way Phil writes Python backends, with checks that Python can only run at import time or not at all.

The scope is the API only. There is no frontend yet, so nothing here describes how a client should display an endpoint (labels, icons, confirmations, cache invalidation), and API docs and agent tools are deferred.

## The backend pattern

Every endpoint is a thin composition of three parts that live in their own modules:

1. **Schemas** define the API contract: an input schema and an output schema. A schema is a record that implements `Json`.
2. **The DAO** builds and runs the query. All filtering happens there, in the database, never in the route.
3. **A transformer** maps a database model to an output schema.

The route body only composes them:

```python
return transformers.post_schema(dao.get_post(session, query.id))
```

The forms don't merge these parts. DAOs and transformers are ordinary functions and schemas are ordinary records. The route forms take over what every route repeats: paths, guards, dependency wiring, decoding, loading the object, and sort, search and paging.

## Shape of a form

A form looks like a function definition with the library's keyword in place of `def`. The first word is the kind, the next is the name, and the parentheses list what it takes:

```python
action posts.delete(post, session: Session, me: Me, available=post.author.id == me.id) -> None:
```

- **Members attach to a group by dotted name** (`posts.delete`). They're top-level declarations, never nested under the group.
- **The body is an ordinary function body.**
- **A docstring is documentation,** as on any function. Nothing is generated from it yet.

### Parameters

| Parameter | Meaning |
|---|---|
| Untyped and first (`post`) | The group's object, loaded by the group's `load`. Its type is `load`'s return type. |
| Typed as a `Json` record (`input: NewPost`) | Decoded from the request body. For a listing, it sits in the body under its parameter name (see [The list request](#the-list-request)). |
| Typed as a dependency (`session: Session`, `me: Me`) | Supplied by a `dependency` (see `serve.md`). |
| With a default (`sort=`, `filters=`, `available=`, `disabled=`) | A setting. It can use the object and the dependencies, and it's evaluated per object or per request, unlike Python defaults. |

Settings are always parameters with defaults. No form has a class-like body of `x = ...` lines.

## The forms

### `group`

```python
group posts(path="/posts", load=dao.get_post)
```

A group is one model's hub. It sets the URL prefix and how to load one object. Member names are unique within the group. `load` is required only if the group has a detail or an object action. A model that only has lists gets a group with just `path`. Who may call a group's members is set by `guards=` on the group, a member or the Router (built, OURO-33; see `serve.md` and the "Guards" section of `decisions.md`).

### Schemas

Schemas are records that implement `Json`, from `json.md`. Rules on values live in checked types, not on fields:

```python
record PostText(str) implements Checked:
    def check(self) -> None raises Invalid:
        length(self.value, 1, 280)

record NewPost implements Json:
    text: PostText
```

What the web forms add:

- **Every input, output and error type must implement `Json`.** A database model doesn't, so it can't be part of an API.
- **A request that doesn't decode never reaches the handler.** The endpoint returns the `ValidationError` (422), listing every problem.
- **Errors are records too.** An error record has a `status` field with a default. Every error an endpoint can raise must have one.
- **Wire naming is set once,** on the `Router` (`names=Names.Camel`).

### `detail`

```python
detail posts(post, session: Session, me: Me) -> PostSchema:
    return transformers.post_schema(post, dao.has_liked(session, me.id, post.id))
```

There's one detail per group, at `GET <path>/{id}`. The group's `load` fetches the object.

### `listing`

```python
listing posts(
    session: Session,
    filters=[Post.author_id, Post.text, Post.posted_at, Post.reply_to],
    sort=[Post.posted_at.desc],
    search=[Post.text, Post.author.handle],
) -> list[PostItemSchema]:
    return dao.posts(session).map(transformers.post_item)
```

- **One unnamed list per group,** plus named ones (`listing posts.timeline`).
- **The DAO returns an unexecuted `Query[T]`** (see `orm.md`). The listing applies the request's filters, sort, search and paging to it in SQL, runs it, then maps the transformer over each row. The function is written as returning a whole list; the endpoint returns one page.
- **`filters`, `sort` and `search` name database columns,** not output fields. A column reached through a relationship (`Post.author.handle`) adds a `JOIN`.
  - `filters` lists the columns a request may filter on. Which filters a column accepts follows from its type (see below).
  - `sort` is the default order, and also the columns a request may sort by. A request can sort by any column in `sort` or `filters` whose type is orderable.
  - `search` lists the string columns that plain-text search looks in.
- **An input schema holds only the list's own parameters,** the ones that aren't column filters, such as which post's replies to list (`RepliesQuery.post`) or a subquery (`UserListQuery.followers_of`).

#### The list request

`POST <path>/query` (or `<path>/<name>/query`) takes:

```json
{
  "query": {"post": 7},
  "filters": [
    {"type": "text", "column": "text", "operation": "contains", "value": "ouro"},
    {"type": "date", "column": "posted_at", "start": "2026-12-01", "finish": null},
    {"type": "null", "column": "reply_to", "is_null": true}
  ],
  "sorts": [{"column": "posted_at", "direction": "desc"}],
  "search": "compiler",
  "limit": 25,
  "offset": 0
}
```

- `query` is the list's input schema, present only when the listing takes one, under its parameter name.
- Every other field is optional. `limit` is 1 to 200, default 25. `offset` is 0 or more, default 0.
- Filter keys follow the listing's naming (`isNull` with camelCase names). Unknown keys are problems. Filters are ANDed, and a column may appear twice. `"filters": null` means none. A non-null `filters` on a listing with no filter columns is a 422.
- A column is named by its field name on the model (`author_id`, `text`). A column through a relationship is named by its path (`author.handle`).

Which filters a column accepts follows from its type:

| Column type | Filters |
|---|---|
| `str` | `text` (`equals`, `contains`, `starts_with`, `ends_with`; case-insensitive except `equals`), `enum` (any of a list of values) |
| `int`, `float` | `range` (`start` and/or `finish`, inclusive) |
| `Date` | `date` (`start` and/or `finish`, inclusive) |
| `DateTime` | `date`, covering whole days in UTC |
| `bool` | `boolean` |
| an enum | `enum`, with values checked against the cases |
| an id | `enum`, a list of ids |
| `T \| None` | the filters for `T`, plus `null` (`is_null: true` or `false`) |

The request is checked before anything runs. Every problem is collected into one `ValidationError` (422): an unknown column or one not in `filters`, a filter that doesn't fit the column's type, an enum value that isn't a case, a malformed id, a sort column that isn't allowed, or a search on a list with no `search` columns. The messages say what would have been accepted, so a client (or an agent) can correct itself.

#### Order

1. When `search` is given, the best text matches first.
2. Then the request's `sorts`, or the declared `sort` when the request has none.
3. Then the id, as the tiebreak, so pages never overlap.

Nulls sort last in both directions. Search matches a row when any `search` column contains the text, case-insensitively.

#### The list response

```json
{"items": [...], "total": 132, "limit": 25, "offset": 0, "has_more": true}
```

`total` counts every row that matches the filters and search, from a count query without ordering. `has_more` is `offset + len(items) < total`. In Ouro it's `record Page[T] implements Json`, which the form wraps around the declared `list[...]`.

### `action`

```python
action posts.delete(
    post,
    session: Session,
    me: Me,
    available=post.author.id == me.id,
) -> None:
    """Delete one of your own posts."""
    dao.delete_post(session, post)
```

- **The name is the action's key.** There's no separate key enum.
- **The object parameter decides the kind.** With one, it's an object action at `POST <path>/{id}/actions/<name>`. Without one, it's a top-level action at `POST <path>/actions/<name>`. An action with no `input` takes an empty body.
- **`available=` says whether the action applies at all** (a `bool`). When it's false, the call is refused with `ActionUnavailable` (403). Example: `like` on a post you already liked.
- **`disabled=` says the action applies but can't run right now, and why** (a `str | None`). When it's a string, the call is refused with `ActionDisabled` (409) carrying that reason. Example: `delete` on a post that already has replies. The UI will show disabled actions with their reason and hide unavailable ones.
- **The order of checks** is: decode the request (422), guards (`serve.md`), load the object (its `load` error, such as 404), `available=` (403), `disabled=` (409), then the body. A refused call never reaches the body, and the attempt is logged with the group, action and user.
- **An action returns a `Json` record or `None`.** A record is sent with 200, `None` as 204 with no body.

#### Errors that keep the action's writes

Raising an error rolls the request's transaction back (`serve.md`). Sometimes an action needs to report a problem *and* keep what it wrote, for example recording a failed attempt before refusing. For that, an action returns an error record as a value instead of raising it:

```python
action posts.publish_draft(post, session: Session, me: Me) -> None | DraftConflict:
    dao.record_attempt(session, post, me.id)
    if dao.has_newer_version(session, post):
        return DraftConflict(code=ConflictCode.Stale, message="A newer version exists")
    dao.publish(session, post)
    return None
```

- **Returned errors commit; raised errors roll back.** That is the whole rule.
- A returned record that has a `status` is sent with that status. Any other record is sent with 200.
- The compiler knows both lists for each action, returned and raised, so both appear in the action's declared responses.

## Full example: chirp

A small Twitter-like API with users, posts, follows, likes and replies.

### `chirp/models.ouro`

Models use the `model` form from `orm.md`. A field typed as another model is a relationship, stored as `<field>_id`.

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

### `chirp/schemas.ouro`

```python
from json import Json
from checks import Checked, Invalid, length

# Checked values

record PostText(str) implements Checked:
    """1 to 280 characters."""
    def check(self) -> None raises Invalid:
        length(self.value, 1, 280)

# Input (column filters come from `filters=`; these are lists' own parameters)

record RepliesQuery implements Json:
    post: PostId

record UserListQuery implements Json:
    followers_of: UserId | None = None
    following_of: UserId | None = None

record NewPost implements Json:
    text: PostText

record ReplyInput implements Json:
    text: PostText

# Output

record AuthorSchema implements Json:
    id: UserId
    handle: str
    name: str

record PostSchema implements Json:
    id: PostId
    author: AuthorSchema
    text: str
    reply_to: PostId | None
    posted_at: DateTime
    likes: int
    replies: int
    liked_by_me: bool

record PostItemSchema implements Json:
    id: PostId
    author: AuthorSchema
    text: str
    posted_at: DateTime
    likes: int
    replies: int

record PostCreated implements Json:
    id: PostId

record UserSchema implements Json:
    id: UserId
    handle: str
    name: str
    bio: str
    joined_at: DateTime
    followers: int
    following: int
    followed_by_me: bool

record UserItemSchema implements Json:
    id: UserId
    handle: str
    name: str

# Errors

record PostNotFound implements Json:
    id: PostId
    status: int = 404

record UserNotFound implements Json:
    id: UserId
    status: int = 404

record CannotFollowSelf implements Json:
    status: int = 422
```

### `chirp/dao.ouro`

Signatures only. The bodies are in `orm.md`. Every function that returns posts loads `Post.author`, because the transformers read it.

```python
def get_post(session: Session, id: PostId) -> Post raises PostNotFound: ...
def get_user(session: Session, id: UserId) -> User raises UserNotFound: ...

def posts(session: Session) -> Query[Post]: ...
def timeline(session: Session, me: UserId) -> Query[Post]: ...
def replies(session: Session, post: PostId) -> Query[Post]: ...
def users(session: Session, followers_of: UserId | None, following_of: UserId | None) -> Query[User]: ...

def has_liked(session: Session, user: UserId, post: PostId) -> bool: ...
def is_following(session: Session, follower: UserId, followee: UserId) -> bool: ...
def follower_count(session: Session, user: UserId) -> int: ...
def following_count(session: Session, user: UserId) -> int: ...

def create_post(session: Session, author: UserId, text: str, reply_to: PostId | None) -> Post: ...
def delete_post(session: Session, post: Post) -> None: ...
def like(session: Session, user: UserId, post: Post) -> None: ...
def unlike(session: Session, user: UserId, post: Post) -> None: ...
def follow(session: Session, follower: UserId, followee: User) -> None: ...
def unfollow(session: Session, follower: UserId, followee: User) -> None: ...
```

### `chirp/transformers.ouro`

```python
def author(user: User) -> AuthorSchema:
    return AuthorSchema(id=user.id, handle=user.handle, name=user.name)

def post_schema(post: Post, liked_by_me: bool) -> PostSchema:
    return PostSchema(
        id=post.id,
        author=author(post.author),
        text=post.text,
        reply_to=post.reply_to,
        posted_at=post.posted_at,
        likes=post.like_count,
        replies=post.reply_count,
        liked_by_me=liked_by_me,
    )

def post_item(post: Post) -> PostItemSchema:
    return PostItemSchema(
        id=post.id,
        author=author(post.author),
        text=post.text,
        posted_at=post.posted_at,
        likes=post.like_count,
        replies=post.reply_count,
    )

def user_schema(user: User, followers: int, following: int, followed_by_me: bool) -> UserSchema:
    return UserSchema(
        id=user.id,
        handle=user.handle,
        name=user.name,
        bio=user.bio,
        joined_at=user.joined_at,
        followers=followers,
        following=following,
        followed_by_me=followed_by_me,
    )

def user_item(user: User) -> UserItemSchema:
    return UserItemSchema(id=user.id, handle=user.handle, name=user.name)
```

### `chirp/posts.ouro`

```python
from web import group, detail, listing, action
from orm import Session
from chirp.auth import Me
from chirp import dao, transformers
from chirp.models import Post
from chirp.schemas import (
    RepliesQuery, NewPost, ReplyInput,
    PostSchema, PostItemSchema, PostCreated,
)

group posts(path="/posts", load=dao.get_post)


detail posts(post, session: Session, me: Me) -> PostSchema:
    """One post, with its like and reply counts."""
    return transformers.post_schema(post, dao.has_liked(session, me.id, post.id))


listing posts(
    session: Session,
    filters=[Post.author_id, Post.text, Post.posted_at, Post.reply_to],
    sort=[Post.posted_at.desc],
    search=[Post.text, Post.author.handle],
) -> list[PostItemSchema]:
    """All posts, newest first. Filter by author, text, date, or replies (reply_to null)."""
    return dao.posts(session).map(transformers.post_item)


listing posts.timeline(
    session: Session,
    me: Me,
    sort=[Post.posted_at.desc],
) -> list[PostItemSchema]:
    """Posts from the people you follow, newest first."""
    return dao.timeline(session, me.id).map(transformers.post_item)


listing posts.replies(
    session: Session,
    query: RepliesQuery,
    sort=[Post.posted_at],
) -> list[PostItemSchema]:
    """Replies to one post, oldest first."""
    return dao.replies(session, query.post).map(transformers.post_item)


action posts.create(session: Session, me: Me, input: NewPost) -> PostCreated:
    """Publish a new post."""
    post = dao.create_post(session, me.id, input.text.value, None)
    return PostCreated(id=post.id)


action posts.reply(post, session: Session, me: Me, input: ReplyInput) -> PostCreated:
    """Reply to this post."""
    reply = dao.create_post(session, me.id, input.text.value, post.id)
    return PostCreated(id=reply.id)


action posts.like(
    post,
    session: Session,
    me: Me,
    available=not dao.has_liked(session, me.id, post.id),
) -> None:
    dao.like(session, me.id, post)


action posts.unlike(
    post,
    session: Session,
    me: Me,
    available=dao.has_liked(session, me.id, post.id),
) -> None:
    dao.unlike(session, me.id, post)


action posts.delete(
    post,
    session: Session,
    me: Me,
    available=post.author.id == me.id,
    disabled="Posts with replies can't be deleted" if post.reply_count > 0 else None,
) -> None:
    """Delete one of your own posts."""
    dao.delete_post(session, post)
```

### `chirp/users.ouro`

```python
from web import group, detail, listing, action
from orm import Session
from chirp.auth import Me
from chirp import dao, transformers
from chirp.models import User
from chirp.schemas import UserListQuery, UserSchema, UserItemSchema, CannotFollowSelf

group users(path="/users", load=dao.get_user)


detail users(user, session: Session, me: Me) -> UserSchema:
    """A profile, with follower counts."""
    return transformers.user_schema(
        user,
        dao.follower_count(session, user.id),
        dao.following_count(session, user.id),
        dao.is_following(session, me.id, user.id),
    )


listing users(
    session: Session,
    query: UserListQuery,
    sort=[User.handle],
    search=[User.handle, User.name],
) -> list[UserItemSchema]:
    """Users by handle. Filter to someone's followers or to who they follow."""
    return dao.users(session, query.followers_of, query.following_of).map(transformers.user_item)


action users.follow(
    user,
    session: Session,
    me: Me,
    available=not dao.is_following(session, me.id, user.id),
) -> None raises CannotFollowSelf:
    if user.id == me.id:
        raise CannotFollowSelf()
    dao.follow(session, me.id, user)


action users.unfollow(
    user,
    session: Session,
    me: Me,
    available=dao.is_following(session, me.id, user.id),
) -> None:
    dao.unfollow(session, me.id, user)
```

### `chirp/app.ouro`

```python
from web import Router, serve
from orm import database, session
from chirp import auth, config
from chirp.posts import posts
from chirp.users import users

APP = Router(
    groups=[posts, users],
    dependencies=[config.database_url, database, session, auth.me],
    guards=[auth.signed_in],
    names=Names.Camel,
)

def main() -> None:
    serve(APP, port=8080)
```

Members live in their group's module. The app lists the groups and the dependencies it uses, and importing a module registers nothing. `chirp/auth.ouro` and `chirp/config.ouro`, and what happens to a request on its way to a handler, are in `serve.md`.

### Endpoints generated

| Declaration | Endpoint |
|---|---|
| `detail posts`, `detail users` | `GET /posts/{id}`, `GET /users/{id}` |
| `listing posts` | `POST /posts/query` |
| `listing posts.timeline` | `POST /posts/timeline/query` |
| `listing posts.replies` | `POST /posts/replies/query` |
| `listing users` | `POST /users/query` |
| `action posts.create` | `POST /posts/actions/create` |
| `action posts.reply`, `.like`, `.unlike`, `.delete` | `POST /posts/{id}/actions/<name>` |
| `action users.follow`, `.unfollow` | `POST /users/{id}/actions/<name>` |

## Compile-time checks

Each of these is reported on the declaration that causes it:

- **An object parameter with nothing to load it:** an object action or detail in a group with no `load`.
- **More than one untyped parameter,** or an untyped parameter that isn't first.
- **Two members with the same name in one group,** or a second unnamed `detail`.
- **Bad `sort=` columns (built):** a column that isn't on the listing's model, a relationship field, a column listed twice, a `sort=` that isn't a list, or `sort=` on a listing that returns a plain list.
- **Bad `search=` columns (built):** the `sort=` problems, plus a column that isn't `str` or `str | None`, a `.desc`, or `search=` on a listing that returns a plain list.
- **Bad `filters` columns (built):** the `sort=` problems, plus a `.desc`, `filters=` on a listing that returns a plain list, or a column whose type has no filters (such as a list or a payload enum). The "has no filters" error can't trigger today, because every column type that can be stored has filters.
- **Two filter columns with the same request name (built):** equal in snake case or camelCase. The error points at the second and labels the first.
- **An `available=` that isn't a `bool`, or a `disabled=` that isn't a `str | None`.**
- **A returned error record** that isn't `Json`.
- **An error without a status:** a raised error record with no `status`.
- **An input, output or error type that doesn't implement `Json`.** Problems inside a `Json` record, such as a field typed as a database model, are reported by `json.md`'s checks.

## Deferred

- **Anything else for a frontend** (a UI is coming, so these come back soon): display metadata on actions (label, icon, confirmation), listing which actions are available or disabled on a detail and on list rows, distinct-value endpoints for filter dropdowns, and telling the client which lists to refetch after an action.
- **API docs and agent tools** (OpenAPI, JSON Schema, tool descriptions from docstrings).
- **Cursor paging,** for lists like the timeline where rows are added at the top while you page. Offset paging first.
- **Semantic search** (embeddings). Plain text search first.
- **Soft delete** (rows with `deleted_at` hidden from every query unless asked for) and **tenancy** (every query scoped to an organisation). Both belong to `orm`.
- **Access levels by area** (viewer, editor, owner per area, with a minimum level per action). Guards and `available=` cover chirp.
- **A `default` for a group's `load`** that builds the object when it doesn't exist yet.
- **Async.** `v1.md` milestone 6.
- **Dependencies, guards, the request lifecycle and testing** are designed in `serve.md`.

## Assumed language additions

- `DateTime`. Ouro has `Date` only.
- Library-defined forms themselves: a form keyword imported from a library, the function-header shape, untyped object parameters, and settings evaluated per object or request.
- Everything `json.md` assumes (`record X(base)`, `Json`, `Checked`).

## Alternatives considered

- **HTTP verb routing** (`route get("/notes/{id}") show(...)`, `@get(...)`, `GET "/x" as name`). Rejected because Phil's backends are organised around lists, details and actions, not methods and paths. The library chooses those.
- **Members nested under a resource block.** Rejected because nesting ties them together through indentation and reads like a class.
- **`action x on Account`, `action[Account] x`, `x: Action[Account]`.** Rejected because a first-time reader can't tell the keyword, the name and the type apart. The function-header shape answers that with syntax people already know.
- **List settings as body bindings** (`tiebreak = number`, `search = [...]`). Rejected because they were Python workarounds and look like class attributes. Clauses after the signature and `@` annotations above it were also considered.
- **List bodies as comprehensions** (`[item(p) for p in posts if ...]`). Rejected because it reads as filtering in the route, even if it compiled to SQL.
- **Generated row types** (`-> Row` per list). Rejected because they're nameless and the same name means different types. Each group has one item schema and one detail schema.
- **A `schema` form with `where` rules on fields.** Replaced by records that implement `Json` and checked types (see `json.md`).
- **`access=` on groups.** Replaced by guards, which work at every layer (see `serve.md`).
- **`ActionExecutionResponse`** (message, `created_id`, `invalidate_queries`) and UI settings on actions (`label`, `icon`, `confirm`, `priority`, `disabled`, `tool`). These came from Phil's Python, where they serve a frontend. Dropped while the scope is just an API; actions return their own record or `None`. Revisit when there's a frontend.
