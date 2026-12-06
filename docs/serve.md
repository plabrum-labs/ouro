# Serve: Dependencies, Guards and the Request Lifecycle

**Changed 2026-12-06:** dependencies are matched by parameter name, Litestar style, checked at compile time (`decisions.md`, "A small compiler; the rest is Ouro"). The by-type rules below are the old design.

Status: partly built (OURO-32, OURO-33). Built: the `dependency` form, `Scope.App` and `Scope.Request`, `dependencies=` on `Router`, `group` and forms with the closest layer winning, lazy per-request creation with reverse cleanup and `Outcome`, the compile errors for missing, duplicate and looping dependencies, and `orm.database` and `orm.session`. Also built (OURO-33): layered `guards=` on `Router`, `group` and members, `Request` as a built-in dependency with `header()` and `bearer()`, and per-endpoint error lists shown on hover. Built (OURO-34): `serve(APP, port=)` with app-scope startup and shutdown, app-scoped `lends`, and a hand-written HTTP/1.1 server in `ouro_rt`. Built (OURO-37): the chirp example in `examples/chirp`, tested in-process with `handle`. `TestClient` is skipped and not planned. Not built yet: creating missing tables at startup (needs a dev/prod mode). The rest is a design sketch and the syntax is provisional.

This is the last part of the web demo. `web-forms.md` defines the routes, `orm.md` the database and `json.md` the wire format. This document covers what runs them: where `Session` and `Me` come from, who may call an endpoint, what happens to a request between the socket and the handler, and how the app starts, stops and is tested.

It's modeled on Litestar: dependencies set at layers with the closest layer winning, guards that add up across layers, cleanup written next to setup with `yield`, and a test client that needs no server. The syntax is Ouro's, and everything Litestar checks when the app starts is a compile error here.

## Goals

- **`web` knows nothing about databases.** It provides dependency injection. `Session` is an ordinary dependency that `orm` provides.
- **Dependencies are matched by type.** A handler that asks for `me: Me` gets whatever dependency returns `Me`. There are no string keys and no marker on the parameter.
- **Two scopes.** An app-scoped dependency is created once at startup. A request-scoped one is created per request.
- **Cleanup sits next to setup.** A dependency that needs cleanup lends its value (`-> T lends`), and the code after `yield` runs when its scope ends.
- **Mistakes are compile errors.** A missing dependency, a scope mismatch or an error without a status is reported when the program compiles, not when the app starts or a request arrives.

## Dependencies

`dependency` is a form, like `action` and `listing`: the keyword where `def` would go, then the name, then what it needs. The parameters are its own dependencies, and the return type is what it provides.

```python
from deps import dependency

dependency me(session: Session, request: Request) -> Me raises Unauthorized:
    """The signed-in user, from the bearer token."""
    ...
```

- **The return type is the key.** Handlers, guards and other dependencies ask for it by type.
- **`scope=` is a setting with a default.** `Scope.Request` is the default. `Scope.App` is chosen explicitly.
- **The docstring is the description,** as with the other forms.
- **Errors are declared with `raises`,** like any function. Errors a request-scoped dependency can raise become responses, so they need a `status` (see [Errors](#errors)).

`dependency` and `Scope` live in a small standard module, `deps`. Both `web` and `orm` import it, so `orm` doesn't depend on `web`.

### Scopes

| Scope | Created | Cleaned up | Examples |
|---|---|---|---|
| `Scope.App` | Once, when `serve` starts, before it accepts requests | When the server shuts down | `Database`, `DatabaseUrl`, an HTTP client |
| `Scope.Request` | The first time a request needs it | When the request ends | `Session`, `Me` |

An app-scoped dependency can't need a request-scoped one. Otherwise the first request's `Me` would be kept for every later request.

The scope is written on the dependency, not inferred. A dependency with no parameters can still need to run per request, such as one that reads the clock.

### Cleanup with `lends`

A dependency that needs cleanup lends its value instead of returning it. This is the language's `lends` (see "Lending and cleanup" in `decisions.md`), not something special to `dependency`: any function can lend, and a dependency is one of the two things that can use a lending function. The other is `with`.

```python
dependency session(db: Database) -> Session lends:
    """One transaction per request."""
    session = db.begin()
    outcome = yield session
    match outcome:
        case Outcome.Ok:
            session.commit()
        case Outcome.Failed:
            session.rollback()
```

The code before `yield` is setup. The code after it runs when the scope ends. `yield` hands back an `Outcome`: `Outcome.Ok` if the scope ended normally, `Outcome.Failed` if the request raised. A dependency that doesn't care writes `yield value` and ignores it.

This is where Ouro differs from Litestar. Litestar throws the handler's exception into the generator at the `yield`, so the cleanup code has to catch an error that could be any type from any handler. Ouro's typed `raises` has no type for that. The dependency gets the outcome as a value instead, and the error itself goes on to become the response.

The language's rules apply: `yield` exactly once on every path that doesn't raise, cleanup that can't raise, and no `return` except passing another loan through. For a dependency, a cleanup step that fails inside the runtime, such as a commit the database refuses, is a runtime failure and the response is a 500.

A dependency can pass on a loan that's defined elsewhere, which is how `orm` reuses its `transaction`:

```python
dependency session(db: Database) -> Session lends:
    return transaction(db)
```

A dependency with no cleanup just returns.

### What `orm` provides

```python
# orm
from deps import dependency, Scope

record DatabaseUrl(str)

def transaction(db: Database) -> Session lends:
    """One transaction: commits if the scope ends normally, rolls back if it raised."""
    session = db.begin()
    outcome = yield session
    match outcome:
        case Outcome.Ok:
            session.commit()
        case Outcome.Failed:
            session.rollback()

dependency database(url: DatabaseUrl, scope=Scope.App) -> Database lends:
    """The SQLite file, opened once at startup."""
    db = connect(url.value)
    yield db
    db.disconnect()

dependency session(db: Database) -> Session lends:
    """One transaction per request."""
    return transaction(db)
```

`orm` can't know the database file, so `database` needs a `DatabaseUrl`, and the app provides one. Configuration is just another dependency.

`transaction` is an ordinary lending function, so scripts and tests use the same one with `with transaction(db) as session:` (see `orm.md`). The commit and rollback logic lives in one place.

`commit`, `rollback` and `disconnect` exist so that `orm`'s own lending functions can call them. App code never calls them, as `orm.md` says.

### What `web` provides

`web` provides one dependency itself: `Request`, which is request-scoped.

| `Request` method | Returns |
|---|---|
| `request.header(name)` | `str \| None` |
| `request.bearer()` | The token from `Authorization: Bearer <token>`, or `None` |

Handlers rarely need `Request`. It's there for dependencies like `me`.

## Guards

A guard is an ordinary function that returns `None` and raises to refuse the request. Its parameters are injected like a handler's.

```python
def signed_in(me: Me) -> None:
    return None
```

`signed_in` does nothing itself. Asking for `Me` runs the `me` dependency, which raises `Unauthorized` when there's no valid token.

Guards are set with `guards=` on the `Router`, a `group` or a member. Unlike dependencies, they add up: a member runs the `Router`'s guards, then its group's, then its own. A guard on the `Router` therefore covers every endpoint, so a member can't become public by forgetting to ask for `me`.

This replaces `access=` from `web-forms.md`.

### `available=` and `disabled=` are enforced

An action's `available=` and `disabled=` settings tell the client whether to show the action and whether it can run. The server also enforces them: calling an action whose `available=` is false for this object returns `ActionUnavailable` (403), and one whose `disabled=` gives a reason returns `ActionDisabled` (409) with that reason. "Only the author can delete" is written once, as `available=post.author.id == me.id`, and needs no guard.

## Layers

Three layers take `dependencies=` and `guards=`: the `Router`, a `group` and a member.

```python
APP = Router(
    groups=[posts, users, admin],
    dependencies=[config.database_url, database, session, auth.me],
    guards=[auth.signed_in],
)

group admin(path="/admin", dependencies=[auth.admin_me], guards=[auth.is_admin])

action posts.import_archive(
    session: Session,
    input: Archive,
    dependencies=[storage.bucket],
) -> None:
```

- **Dependencies: the closest layer wins.** Each member's dependencies are the `Router`'s, then its group's, then its own, and a later layer replaces an earlier dependency that returns the same type. `auth.admin_me` also returns `Me`, so it replaces `auth.me` for every member of `admin`.
- **A dependency's own needs come from the member's set too.** If a group replaced `Session`, the `Router`'s `me` would get that `Session` when it runs for that group.
- **Guards add up,** from the outside in.
- **A group-level app-scoped dependency is still created once,** at startup. Only that group's members can use it.

The app lists what it uses, because importing a module registers nothing.

## Errors

Every error a request can produce is a record that implements `Json` and has a `status`. There are no exception handlers to register: the record is the response body, and its `status` is the response status.

| Where it comes from | Example | Status |
|---|---|---|
| No route matches | | 404 |
| The request doesn't decode | `ValidationError` from `json.md` | 422 |
| A dependency or guard raises | `Unauthorized` | the record's `status` |
| The group's `load` raises | `PostNotFound` | the record's `status` |
| `available=` is false | `ActionUnavailable` | 403 |
| `disabled=` gives a reason | `ActionDisabled` | 409 |
| The handler returns an error record (the transaction commits) | `DraftConflict` | the record's `status` |
| The handler raises | `CannotFollowSelf` | the record's `status` |
| A runtime failure | a crash, or a failed commit | 500 |

Because every function declares what it raises, the compiler knows the full list of errors for each endpoint: its guards', its dependencies', its `load`'s and its handler's. The test client knows them too. A 500 only comes from a crash, and the log gives the Ouro source location.

## The request lifecycle

For `POST /posts/42/actions/like`:

| Step | Can fail with |
|---|---|
| 1. Match the route to `posts.like`. | 404 |
| 2. Decode `42` as a `PostId` and decode the body. Nothing touches the database before this. | 422 |
| 3. Run the guards. `signed_in` needs `Me`, so `me` runs, which needs `Session`, so `session` runs first. | 401 |
| 4. Run the group's `load`, `dao.get_post`, with the same `Session`. | 404 |
| 5. Check `available=`, then `disabled=`. | 403, 409 |
| 6. Run the handler. | its declared errors, raised or returned |
| 7. Encode the response. | |
| 8. Clean up request dependencies in reverse order. `session` commits. | 500 if the commit fails |
| 9. Send the response. | |

- **Request dependencies are created when first needed,** and each runs at most once per request. Everything in the request shares the same `Session`, so everything sees one transaction.
- **The compiler works out which dependencies each member needs.** A member that never asks for `Session`, directly or through its guards, dependencies or `load`, never opens a transaction.
- **If anything raises in steps 3 to 6,** the dependencies created so far are cleaned up with `Outcome.Failed`, and the error is sent.
- **An error the handler returns** (see "Errors that keep the action's writes" in `web-forms.md`) is an ordinary result: cleanup runs with `Outcome.Ok`, so the transaction commits, and the record is sent with its `status`.
- **Cleanup happens before sending,** so a client never sees a success that then fails to commit.

### Startup and shutdown

```python
def main() -> None:
    serve(APP, port=8080)
```

On startup, `serve` creates the app-scoped dependencies in the order they need each other: `database_url`, then `database`. If one raises, lenders already created are cleaned up with `Outcome.Failed`, the program traps at that dependency's declaration (exit 101), and nothing listens. Creating missing tables from the models in development is not built (`orm.md` defers migrations).

On shutdown (Ctrl-C; a second Ctrl-C kills the process), the server stops accepting requests, finishes the current one, and runs the app-scoped cleanup in reverse order with `Outcome.Ok`.

App-scoped dependencies cover what Litestar's `on_startup`, `on_shutdown` and `lifespan` are used for.

### Concurrency

The server handles one request at a time. That suits SQLite with one transaction per request, and `v1.md` allows a single-threaded executor. Handlers and dependencies are ordinary functions, not `async`. The runtime does the I/O underneath.

### Runtime

The server, JSON and the SQLite binding live in `ouro_rt`, the runtime crate linked into every program. Apps only see them as Ouro modules. Errors and crashes are reported at Ouro source locations, never Rust ones.

- **HTTP/1.1 is written by hand** on the standard library's `TcpListener`. It reads the request line and headers, reads the body by `Content-Length`, removes the query string before routing, calls the generated router, writes the response, and closes the connection.
- **Slow and oversized requests are cut off.** With one request at a time, a client sending bytes slowly would hold up everyone else, so the server sets read and write timeouts and limits the size of headers (16 KiB, 431) and bodies (1 MiB, 413), with 10 second timeouts (408 on a slow read).
- **Not supported:** chunked request bodies (411), keep-alive, TLS and HTTP/2. A proxy in front handles TLS in production.
- **JSON is written by hand.** The parser turns text into a JSON value, and the decoders the compiler generates walk that value, collecting every problem for the `ValidationError`. The encoder writes the generated output directly.
- **SQLite comes from the `rusqlite` crate** with its `bundled` feature, which builds SQLite into the program so nothing has to be installed. It's `ouro_rt`'s only dependency.

If handling several requests at once is needed later, only the server inside `ouro_rt` changes. Apps don't.

## Testing

`TestClient` isn't built, and `examples/chirp/main.ouro` shows the current way: plain functions calling `handle` on a seeded in-memory database. The rest of this section is the sketch.

`TestClient` runs the app in-process, without a socket. It takes `dependencies=` as one more layer outside the `Router`, so it replaces dependencies everywhere:

```python
dependency memory_db(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(":memory:")

dependency alice(session: Session) -> Me:
    return Me(id=UserId(1), handle="alice")

def check_like() -> None:
    client = TestClient(APP, dependencies=[memory_db, alice])
    created = client.posts.create(NewPost(text=PostText("hi")))
    client.posts.like(created.id)
    post = client.posts.get(created.id)
    print(post.likes)
```

`orm.database` still opens the database. It only gets a different URL. The client has one typed method per endpoint, so a call with the wrong input type is a compile error, and the errors it can return are the endpoint's declared errors.

## Full example: chirp

Built as `examples/chirp` with flat imports; see its README for the differences.

The routes are in `web-forms.md` and the DAO in `orm.md`. These are the remaining files.

### `chirp/config.ouro`

```python
from deps import dependency, Scope
from orm import DatabaseUrl

dependency database_url(scope=Scope.App) -> DatabaseUrl:
    """Where the SQLite file lives."""
    return DatabaseUrl("chirp.db")
```

### `chirp/auth.ouro`

There's no login endpoint yet. A seed script creates users and tokens.

```python
from deps import dependency
from web import Request
from orm import Session, model
from chirp.models import User, UserId
from chirp.schemas import Unauthorized

model Token(table="tokens"):
    id: TokenId
    user: User
    secret: str

record Me:
    id: UserId
    handle: str

dependency me(session: Session, request: Request) -> Me raises Unauthorized:
    """The signed-in user, from the bearer token."""
    secret = request.bearer()
    if secret is None:
        raise Unauthorized()
    token = session.query(Token).load(Token.user).where(Token.secret == secret).first()
    if token is None:
        raise Unauthorized()
    return Me(id=token.user.id, handle=token.user.handle)

def signed_in(me: Me) -> None:
    return None
```

`Unauthorized` sits with chirp's other errors:

```python
# chirp/schemas.ouro
record Unauthorized implements Json:
    status: int = 401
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

## Compile-time checks

Each is reported on the declaration that causes it:

- **A missing dependency.** `posts.like needs Me; nothing provides it`, naming every place in the member's chain that asks for it.
- **Two dependencies for the same type in one layer.**
- **Dependencies that need each other in a loop.**
- **An app-scoped dependency that needs a request-scoped one,** reported on the app-scoped dependency.
- **Lending problems** (a path that yields twice or not at all, cleanup that can raise, a plain call to a lending function) are language errors, reported the same way in a dependency as in any function. See "Lending and cleanup" in `decisions.md`.
- **An error without a `status`** that a request-scoped dependency or a guard can raise. App-scoped errors only happen at startup, so they don't need one.
- **A guard that returns something other than `None`.**

## Deferred

- **Login.** Chirp uses tokens created by a seed script.
- **Middleware, CORS, static files, WebSockets.**
- **Handling more than one request at a time.** This needs the async work in `v1.md` milestone 6, and a look at sharing app-scoped values between requests.
- **A per-request `opt`** like Litestar's, for guards that need settings from the endpoint.

## Assumed language additions

- `lends`, `yield` and `with` ("Lending and cleanup" in `decisions.md`). The compiler splits a lending function's body into setup and cleanup at the `yield`, keeping the setup's local bindings for the cleanup. `yield` gives back an `Outcome`.
- Library-defined forms (`dependency`), as in `web-forms.md`.
- Tests as plain functions that use `TestClient`. Ouro has no test runner or `assert` yet.

## Alternatives considered

- **Litestar's string keys** (`dependencies={"session": Provide(get_session)}`, then a parameter named `session`). Rejected: a typo is found when the app starts, not when it compiles. Matching by type needs no names at all.
- **Plain functions with the scope on the `Router`** (`app_scope=[...]`, `request_scope=[...]`). Rejected: a function's scope is a fact about the function, so it belongs where the function is declared.
- **A block with settings** (`session extends dep:` with `lifecycle=...` inside). Rejected because forms don't have class-like bodies of `x = ...` lines, and Ouro has no `extends`. The function-header shape carries the same settings as parameters.
- **Cleanup through a contract** (`record Session implements Closes`). Rejected: it puts a rule about requests on the type, two dependencies returning the same type couldn't clean up differently, and nothing says the hook will be called.
- **Cleanup as a setting** (`dependency session(db, close=finish)`). It works, but setup and cleanup end up in two functions. `yield` keeps them together.
- **Throwing the error in at `yield`**, as Litestar does. Rejected: the cleanup code would have to catch an error of any type. An `Outcome` value says what it needs to know.
- **`yield` only inside `dependency`,** with `-> Session` as the return type. This was the first version of this doc. Rejected: a library form can't give a keyword a meaning the language doesn't have, the signature claimed a plain call returns a `Session`, and scripts couldn't reuse the cleanup.
- **A `Scoped[T]` return type** instead of the `lends` clause. It would make a loan an ordinary value that can be passed around, but the mistake (calling it plainly) would be reported where the value is used, not at the call. `lends` reports it at the call.
- **`Session` built into `web`** (`Router(database=...)`). Rejected: `web` shouldn't know about databases, and `orm` needs sessions outside web requests later.
- **`access=` on groups.** Replaced by guards, which work at every layer and add up.
