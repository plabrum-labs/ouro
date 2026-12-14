# Plan: a small compiler, the rest is Ouro

Goal: web, ORM and dependencies as Ouro libraries over a Rust escape hatch, with the compiler-known code deleted; then `posting` as a library macro; then the primitive types as library records over Rust. One commit per group, `just ci` green after each. Test new behaviour with unit tests and by using it in an example (`CLAUDE.md`, "Tests"); the old fixtures are gone, so the legacy code in `constructs/{web,orm,deps,guards}` is the reference for what to port.

Done: macros, `quote`, compile-time lists, `and`/`or`/`elif` as macros; `Json`, `Eq`, `Show` as derive macros; G1 escape hatch (`rust.T`, then `extern def` in place of `rust_call`); G2 legacy modules renamed `legacy_*`, SQLite and HTTP glue moved into the runtime; G3 `*xs` in list literals, expression and method-position macros, reading compile-time lists; G4 `deps` (`Scope`, `dependency`) and `orm` (`Database`, `Session`, `transaction`, `create_tables`, `model`, `add`/`update`/`delete`), tested in `constructs/{dependencies,models}`.

Calls made in G4, for review:

- `definition` reads the current module too; a use reading a later declaration waits until it is expanded.
- Defaults and static methods now exist (P1): the `model` macro gives `id` the default `UserId.unsaved()`, so `add` builds `User(...)` and calls `inserted(session)`; `update` is `replace(row, ...).saved(session)`; `delete` is the generic method `Session.delete[K, T: Model[K]](self, row)`; `select_where(cond)` is one over a `Condition`, written without a macro (P5).
- A relationship (`author: User`) is the field `author_id: UserId` plus a hidden `_author: User | None` read by the property `author`, which traps with "`Post.author` isn't loaded" at the reader. Optional relationships, enum and date columns are rejected for now.
- Lenders, methods and properties that can trap take the caller's location (`__loc`), like functions.

## Design

- A macro takes syntax and returns syntax, at compile time. It rejects shapes with `error(node, "...")`, builds code with `quote:`, and can read another declaration with `definition(name)`, which includes items collected into a value.
- Deriving is a macro on a contract: `contract Json(derive=json_derive)`. Hand-written hooks win (`definition(X).methods`). Contracts for types are bounds (`T: Json`), never values.
- Compile-time lists: a record field defaulting to `collected()`; `collect(target, item)` appends from any module; readers see the final list.
- The escape hatch is only `rust.T` (names `runtime/src/rust.rs` re-exports) and `extern def f(x: T) -> R`: a function of the runtime module named like the file (`ouro_rt::orm` for `orm.ouro`), called through one typed wrapper; a name ending in `_at` takes the caller's location. Shipped modules only. Opaque runtime types are `rust::Opaque<T>`, which has `Nullable` from one impl.
- What stays in the compiler: lexer, parser, fixed grammar; the type system; control flow; operators, indexing, literals, f-strings (tied to contracts); a short list of known names; macros and compile-time evaluation; the escape hatch; codegen, build, diagnostics, LSP.
- Expression macros: `name(args)` or `recv.name(args)` expands when `name` is an imported macro (receiver is `use.on`, positional args are `args`, `k=v` are settings).
- Macros sit in the modules users import (`web`, `orm`, `deps`, `json`); big helpers go in shipped-only modules (`web_listing`, `orm_sql`). `builtins` prebuilds every shipped module with macros, with `ouro_rt`'s `orm` feature on.
- Actions and routers: `post_actions = ActionGroup(model=Post, load=dao.get_post)` is a plain value; `action delete on post_actions:` has settings (`label` required, `icon`, `confirm`, `priority`, `tool`) and hooks `available`, `disabled`, `run`; `run` returns `ActionExecutionResponse` (message, `created_id`, `invalidate`). `detail <name>:` and `listing <name>:` are routes (`GET /{id}`, `POST /lists/<name>`) taking `actions=`. A router is plain HTTP: `router posts(path="/posts", routes=[get_post, *post_actions.routes], ...)`; it exposes `.routes`, already prefixed.
- Dependencies are matched by parameter name, closest layer first; a missing name or a wrong type is a compile error. Lenders clean up in reverse with `Outcome`; an error with a `status` becomes a response; decode failures are 422. App-scoped values live in a runtime `rust.AppScope` filled by the router's generated `startup`. A router without `path` is the app and reports missing names.
- `model` makes the record implement `Model[UserId]` (`table()`, `columns()`, `from_row`, `key()`), adds an `XId(int)` record, an `<f>_id` field per relationship, and a property that traps at runtime when not loaded. Tables register through a `collected()` field read by `create_tables`. ORM macros: `query`, `add`, `update`, `where`, `load`, `select`, `order_by`; `all`, `first`, `count`, `exists`, `limit`, `offset`, `delete`, `map` are ordinary generic methods.
- Primitives become records over Rust (`record int(rust.i64)`), in one implicit std module `core` with the operator contracts (`Add`, `Sub`, `Mul`, `Div`, `Neg`, `Ord`, `Eq`, `Index`), `Iterable[T]` (`def items(self) -> rust.Iter[T]`), `Show`, `Json`, `JsonValue`, `Problems`, `Names`. Dates go in an implicit `dates` module.
- Out of scope: `Hash`, sets; inline Rust; `rust.T` in user code; `tuple` as a library type; matching on quoted patterns; `Checked` as a derive.

## Remaining groups

The remaining API is scaffolded as checked signatures: a `...` body is a stub (calling one is a compile error) and a macro that isn't written returns an "isn't implemented yet" error. Each is marked `TODO(Gn)`; `grep -rn "TODO(G" compiler/src/driver/source/library` is what's left. `orm.ouro` (queries), `web.ouro` and `regex.ouro` are type-checked by `library_modules_check_cleanly`; `library/next/core.ouro` and `next/dates.ouro` can only be parsed until their names stop being built-in.

- **G5** ORM queries: `Query[T]`, `query`/`where` to SQL (optional filters, `and`/`or`, `in` subqueries, string methods, errors for what can't run in SQL); `all`, `first`, `count`, `exists`, `delete`; `load` (JOINs), `select`, `order_by`/`.desc`, `limit`/`offset`, `update(field=...)`, `map`.
- **G6** `web`: `Request`, `Response`, `Route`, `Router`, `handle`/`serve` as Ouro; `router` macro (prefixing, nested `.routes`, duplicate method+path, `names=`); `detail`; request-scoped dependencies by name; app scope; layered `guards=`, outermost first.
- **G7** `ActionGroup` and `action` (check order, returned vs raised errors); `listing` over a `Query` (`sort`/`search`/`filters` in SQL, `Page[T]`, in-memory paging for `list[T]`, `actions=` per row).
- **G8** Port `examples/notes_api`; rewrite `examples/chirp` in the new syntax.
- **G9** Delete `constructs/{web,orm,deps,guards}`, `legacy_*.ouro`, legacy json helpers, `DeclHead::Form`, resolver form words, LSP special cases and old grammar rules.
- **G10** `posting` as a macro in the ledger modules (`examples/ledger`, `examples/orders`): `def`s in a use's block may omit annotations; `module X implements C` may carry extra constants; `substitute(syntax, name, replacement)`. Then delete compiler `posting`.
- **G11** `Iterable`, implicit `core`. (Operator contracts `Equals`, `NotEquals`, `Lt`, `Le`, `Gt`, `Ge`, `BitAnd`, `BitOr`, `Invert` landed in P5, in the prelude.)
- **G12–G13** `bool`, `int`, `float`, then `str`, `list` into `core`, removing each type's compiler tables and LSP builtin hover.
- **G14** Dates and regex as std Ouro over `extern def`; Json for primitives in `core`.
