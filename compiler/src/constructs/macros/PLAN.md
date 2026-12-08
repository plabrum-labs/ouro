# Plan: a small compiler, the rest is Ouro

Goal: web, ORM and dependencies as Ouro libraries over a Rust escape hatch, with the compiler-known code deleted; then `posting` as a library macro; then the primitive types as library records over Rust. One commit per group, `just ci` green after each. Test new behaviour with unit tests and by using it in an example (`CLAUDE.md`, "Tests"); the old fixtures are gone, so the legacy code in `constructs/{web,orm,deps,guards}` is the reference for what to port.

Done: macros, `quote`, compile-time lists, `and`/`or`/`elif` as macros; `Json`, `Eq`, `Show` as derive macros; G1 escape hatch (`rust.T`, `rust_call`); G2 legacy modules renamed `legacy_*`, SQLite and HTTP glue moved into the runtime; G3 `*xs` in list literals, expression and method-position macros, reading compile-time lists; G4 `deps` (`Scope`, `dependency`) and `orm` (`Database`, `Session`, `transaction`, `create_tables`, `model`, `add`/`update`/`delete`), tested in `constructs/{dependencies,models}`.

Calls made in G4, for review:

- `definition` reads the current module too; a use reading a later declaration waits until it is expanded.
- A method without `self` is allowed when a macro made it (`User.unsaved_id()`, `from_row`). Hand-written records still need `self`. Functions have no parameter defaults, so `add` builds the record (`User(id=User.unsaved_id(), ...)`, checked like any constructor) and calls `inserted(session)`; `update` is `replace(row, ...).saved(session)`.
- `delete` is a macro too (generic methods aren't supported): `session.delete(row)` is `delete_row(session, row)`.
- A relationship (`author: User`) is the field `author_id: UserId` plus a hidden `_author: User | None` read by the property `author`, which traps with "`Post.author` isn't loaded" at the reader. Optional relationships, enum and date columns are rejected for now.
- Lenders, methods and properties that can trap take the caller's location (`__loc`), like functions.

## Design

- A macro takes syntax and returns syntax, at compile time. It rejects shapes with `error(node, "...")`, builds code with `quote:`, and can read another declaration with `definition(name)`, which includes items collected into a value.
- Deriving is a macro on a contract: `contract Json(derive=json_derive)`. Hand-written hooks win (`definition(X).methods`). Contracts for types are bounds (`T: Json`), never values.
- Compile-time lists: a record field defaulting to `collected()`; `collect(target, item)` appends from any module; readers see the final list.
- The escape hatch is only `rust.T` (names `runtime/src/rust.rs` re-exports) and `rust_call("m::f", ...)` (typed from the enclosing function's return type; a runtime function taking `&Loc` gets a hidden `loc` parameter). Shipped modules only.
- What stays in the compiler: lexer, parser, fixed grammar; the type system; control flow; operators, indexing, literals, f-strings (tied to contracts); a short list of known names; macros and compile-time evaluation; the escape hatch; codegen, build, diagnostics, LSP.
- Expression macros: `name(args)` or `recv.name(args)` expands when `name` is an imported macro (receiver is `use.on`, positional args are `args`, `k=v` are settings).
- Macros sit in the modules users import (`web`, `orm`, `deps`, `json`); big helpers go in shipped-only modules (`web_listing`, `orm_sql`). `builtins` prebuilds every shipped module with macros, with `ouro_rt`'s `orm` feature on.
- Actions and routers: `post_actions = ActionGroup(model=Post, load=dao.get_post)` is a plain value; `action delete on post_actions:` has settings (`label` required, `icon`, `confirm`, `priority`, `tool`) and hooks `available`, `disabled`, `run`; `run` returns `ActionExecutionResponse` (message, `created_id`, `invalidate`). `detail <name>:` and `listing <name>:` are routes (`GET /{id}`, `POST /lists/<name>`) taking `actions=`. A router is plain HTTP: `router posts(path="/posts", routes=[get_post, *post_actions.routes], ...)`; it exposes `.routes`, already prefixed.
- Dependencies are matched by parameter name, closest layer first; a missing name or a wrong type is a compile error. Lenders clean up in reverse with `Outcome`; an error with a `status` becomes a response; decode failures are 422. App-scoped values live in a runtime `rust.AppScope` filled by the router's generated `startup`. A router without `path` is the app and reports missing names.
- `model` makes the record implement `Model` (`table()`, `from_row`), adds an `XId(int)` record, an `<f>_id` field per relationship, and a property that traps at runtime when not loaded. Tables register through a `collected()` field read by `create_tables`. ORM macros: `query`, `add`, `update`, `where`, `load`, `select`, `order_by`; `all`, `first`, `count`, `exists`, `limit`, `offset`, `delete`, `map` are ordinary generic methods.
- Primitives become records over Rust (`record int(rust.i64)`), in one implicit std module `core` with the operator contracts (`Add`, `Sub`, `Mul`, `Div`, `Neg`, `Ord`, `Eq`, `Index`), `Iterable[T]` (`def items(self) -> rust.Iter[T]`), `Show`, `Json`, `JsonValue`, `Problems`, `Names`. Dates go in an implicit `dates` module.
- Out of scope: `Hash`, dicts, sets; inline Rust; `rust.T` in user code; `tuple` as a library type; matching on quoted patterns; `Checked` as a derive.

## Remaining groups

- **G5** ORM queries: `Query[T]`, `query`/`where` to SQL (optional filters, `and`/`or`, `in` subqueries, string methods, errors for what can't run in SQL); `all`, `first`, `count`, `exists`, `delete`; `load` (JOINs), `select`, `order_by`/`.desc`, `limit`/`offset`, `update(field=...)`, `map`.
- **G6** `web`: `Request`, `Response`, `Route`, `Router`, `handle`/`serve` as Ouro; `router` macro (prefixing, nested `.routes`, duplicate method+path, `names=`); `detail`; request-scoped dependencies by name; app scope; layered `guards=`, outermost first.
- **G7** `ActionGroup` and `action` (check order, returned vs raised errors); `listing` over a `Query` (`sort`/`search`/`filters` in SQL, `Page[T]`, in-memory paging for `list[T]`, `actions=` per row).
- **G8** Port `examples/notes_api`; rewrite `examples/chirp` in the new syntax.
- **G9** Delete `constructs/{web,orm,deps,guards}`, `legacy_*.ouro`, legacy json helpers, `DeclHead::Form`, resolver form words, LSP special cases and old grammar rules.
- **G10** `posting` as a macro in the ledger modules (`examples/ledger`, `examples/orders`): `def`s in a use's block may omit annotations; `module X implements C` may carry extra constants; `substitute(syntax, name, replacement)`. Then delete compiler `posting`.
- **G11** Operator contracts, `Iterable`, implicit `core`.
- **G12–G13** `bool`, `int`, `float`, then `str`, `list` into `core`, removing each type's compiler tables and LSP builtin hover.
- **G14** Dates and regex as std Ouro over `rust_call`; Json for primitives in `core`.
