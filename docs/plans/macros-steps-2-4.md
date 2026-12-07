# Macros steps 2 to 4

Goal: Json, Eq and Show as derive macros on their contracts (2a); web, ORM and dependencies as Ouro libraries over a Rust escape hatch, with the compiler-known code deleted (2b); `posting` as a library macro (3); primitive types as std records over Rust (4). One commit per step, `just ci` green after each.

Source of truth: `docs/decisions.md`, "A small compiler; the rest is Ouro"; `docs/web-forms.md`; the note at the top of `docs/serve.md`.

## Decisions made while planning (internal; need Phil's review where marked)

1. `json_derive`, `eq_derive`, `show_derive` live in the shipped `macros` module. Shipped modules may use shipped macros in their own module (the compiler runs the prebuilt, linked copy), so `enum Kind implements Eq` keeps working. After changing a derive macro, run `just builtins` twice. The prelude's `derive=` names see `macros` the way `and`/`or`/`elif` do.
2. A derive gets `use.on` = the type's name and returns `def`s; it skips hooks in `definition(X).methods`.
3. Each contract for types becomes a Rust trait; a hook without `self` is an associated fn; `T: C` is a trait bound; a generic record gets `impl<T: C> C for R<T>`.
4. Both derived Json hooks take `names: Names` last; `encode(names=...)` and `decode(text, names=...)` keep today's API.
5. 2a stopgaps: `JsonValue` and `Problems` are Ouro in `json.ouro`, with `parse`/`render` bodies written by the compiler until 2b's `rust_call`. Json for built-in types is hand-written Ouro in `json.ouro`, linked by the compiler. The old Json codegen survives only as a private helper for legacy web until 2b deletes it.
6. Escape hatch: `rust.T` names are what `runtime/src/rust.rs` re-exports; `rust_call("m::f")` calls `ouro_rt::m::f`; allowed only in shipped modules (same gate as `ouro_regex`); tested with a test-only `ouro_testlib_rust`. New folder `constructs/rust/`, fixtures `tests/fixtures/rust/`.
7. A shipped function calling a runtime function that takes `&Loc` gets a hidden trailing `loc` parameter, so traps point at user code.
8. To stay green in 2b, the compiler-known modules are first renamed `legacy_web`, `legacy_orm`, `legacy_deps`, and deleted at the end of 2b.
9. **(review)** Expression macros include method position: `name(args)` or `recv.name(args)` expands when `name` is an imported macro (receiver = `use.on`, positional = `args`, `k=v` = settings). ORM macros: `query`, `add`, `update`, `where`, `load`, `select`, `order_by`; `all`, `first`, `count`, `exists`, `limit`, `offset`, `delete`, `map` are ordinary generic methods. Keeps the `orm.md` API.
10. `model` makes the record implement a `Model` contract (`table()`, `from_row`), plus an `XId(int)` record, an `<f>_id` field per relationship, and a property that traps at runtime when not loaded. Tables register through a `collected()` field read by `create_tables`.
11. `definition(value)` includes items collected into the value; the expand stage puts off a use that reads such a value until no unexpanded `... on <value>` use is left.
12. **(review)** The router macro writes typed Ouro per route (lets for providers, nested `with` for lenders, `try`/`except` turning errors with a `status` into a `Response`). App-scoped values live in a runtime `rust.AppScope` keyed by name, filled by the router's generated `startup`; `handle` runs startup each call. A router without `path` is the app: it wires every nested route with every layer and reports missing names; a router with a `path` leaves unresolved names to the app. The `app_lends_without_serve` trap fixture becomes a pass fixture.
13. Regex stays `ouro_regex.full_match`, written as Ouro over `rust_call`.
14. One implicit std module `core` holds bool, int, float, str, list, `Iterable`, the operator contracts, `Eq`, `Show`, `Json`, `JsonValue`, `Problems`, `Names` (one module because import cycles are banned). `json` re-exports `Json`. Dates go in an implicit `dates` module importing `core`. `Type::Int` etc. stay as handles on the known names.
15. Macros sit in the modules users import (`web`, `orm`, `deps`, `json`); big helpers go in internal shipped-only modules (`web_listing`, `orm_sql`). `builtins` prebuilds every shipped module with macros and turns on `ouro_rt`'s `orm` feature.

## 2a: derives

1. Narrowing on attribute access (`if rec.fields is None: return ...`) in checker, codegen and LSP; drop the workaround locals in `macros.ouro`. Files: `pipeline/sema/flow*`, `checker/exprs.rs`, `codegen/exprs.rs`, `library/macros.ouro`, `tests/fixtures/control/pass/narrow_attribute.ouro`. Check: `just fixtures control && just builtins && just test-lsp`.
2. Holes that stand for a type: `{t}`, `list[{t}]` in quoted type positions (params, returns, annotations, fields): parse, encode, decode, fmt, grammar, hover. Files: `constructs/macros/{parse,encode,decode,fmt}.rs`, `grammar.js`, `tests/fixtures/macros/pass/type_holes/`. Check: `just test-construct macros && just grammar`.
3. Hooks without `self` in contracts for types, callable on `Self`, a record/enum name or a type parameter, never on a type expression; lowered to associated fns. Files: `constructs/contracts/{types,check,codegen}.rs`, `constructs/macros/unroll.rs`. Check: `just test-construct contracts`.
4. Contracts for types as bounds: `T: Show`, `T.hook(...)`, Rust traits; generic records implement conditionally per concrete type; type argument inferred from expected type (`x: T | P = f(...)`); `list[C]` as a value rejected. Files: `contracts/{types,codegen}.rs`, `sema/infer.rs`, `checker/calls.rs`, contract fixtures. Check: `just test-construct contracts`.
5. `quote: <expr>` in any expression position, with fmt and grammar. Files: `constructs/macros/parse.rs`, `fmt.rs`, `grammar.js`, `tests/fixtures/macros/pass/quote_expr/`. Check: `just test-construct macros && just grammar`.
6. `definition(...)` views: `.methods` (name, params, returns, takes self), `.variants` (with payload fields), `.base`, `.type_params`. Files: `library/macros.ouro`, `constructs/macros/{decode,expand}.rs`, `tests/fixtures/macros/pass/definition_views/`. Check: `just builtins && just test-construct macros`.
7. `contract X(derive=m)`: for each `implements X`, call `m` with `use.on = X`, splice returned `def`s as methods, then check `implements`; hand-written hooks win. Parse, check, fmt, grammar, hover. Files: `constructs/contracts/{parse,check,fmt}.rs`, `constructs/macros/expand.rs`, `grammar.js`, `tests/fixtures/macros/pass/derive_user/`. Check: `just test-construct macros && just test-construct contracts && just grammar`.
8. Show as a derive: `show_derive`; prelude `contract Show(derive=show_derive)`; delete `fields(Self)`/`type_name(Self)` unrolling. Files: `library/macros.ouro`, `prelude.ouro`, `constructs/macros/unroll.rs`, show fixtures, generated builtins. Check: `just builtins` twice, `just test-construct macros`.
9. Eq as a derive: `eq_derive` for records and enums (match arms); prelude `contract Eq(derive=eq_derive): def eq(self, other: Self) -> bool`; `==`, `in`, `T: Eq` lower to `eq`; delete compiler field-by-field Eq; one-value records keep implicit Eq. Files: `library/macros.ouro`, `prelude.ouro`, `constructs/records/check.rs`, `codegen.rs`, `constructs/operators/check.rs`, Eq fail snapshots. Check: `just builtins` twice, `just test-construct records && just test-construct operators`.
10. JSON values in Ouro: `enum JsonValue`, `Problems` (`at`, `join`, `items`), `parse`/`render` (compiler bodies over `ouro_rt::json`), `field`, `field_or`, `unknown_keys` in `json.ouro`; nothing switches yet. Files: `library/json.ouro`, `constructs/json/codegen.rs`, `tests/fixtures/json/pass/json_value.ouro`. Check: `just fixtures json`.
11. Json as a derive: `json_derive` for records, one-value records (Checked included), generics, enums with payloads, `names`; `contract Json(derive=json_derive)` with `to_json`, `from_json`, `encode`, `decode`; link built-in impls; remove resolver-provided `Json` and `json/check.rs` diagnostics; old codegen becomes a private legacy-web helper; port `tests/fixtures/json/`. Files: `library/{macros,json}.ouro`, `constructs/json/*`, `sema/resolve/imports.rs`, `constructs/web/codegen.rs`. Check: `just builtins` twice, `just fixtures json && just fixtures web && just test-guide`.
12. 2a docs: `decisions.md` (2a done, calls for review), `json.md`, `architecture.md`, `judgment-calls.md`, guide JSON section if output changed. Check: `just test-guide`.

## Remaining work, regrouped (2026-12-07)

The original steps 13 to 46 are kept below for detail; they are carried out in these larger groups, one commit each.

Fixtures: port behaviours, not files. Each rule in `web-forms.md`, `serve.md` and `orm.md` (each setting, hook, compile error and trap) gets one fixture; chirp and the serve test cover how pieces fit. Before deleting old fixtures, list any rule only they cover and port just those.

- G1 (13-14) escape hatch: `rust.T` and `rust_call`.
- G2 (15-17) rename legacy modules; SQLite and HTTP glue into the runtime.
- G3 (18-20) `*xs` in list literals, expression macros, reading compile-time lists.
- G4 (21-22) `deps` library; ORM sessions, models, writes.
- G5 (23-24) ORM queries.
- G6 (25-27) `web`: router, `detail`, dependencies by name, app scope, guards.
- G7 (28-29) `ActionGroup`, `action`, `listing`.
- G8 (30-32) port notes_api and the serve test, rewrite chirp, rewrite the guide sections.
- G9 (33-35) delete legacy code and fixtures; 2b docs.
- G10 (36-38) `posting`.
- G11 (39-41) operator contracts, `Iterable`, implicit `core`.
- G12 (42) `bool`, `int`, `float`.
- G13 (42) `str`, `list`.
- G14 (43-46) dates, regex, Json for primitives, step 4 docs.

## Original step detail

## 2b: escape hatch, then web, ORM and dependencies

13. `rust.Name[T, ...]` types (shipped modules only), `record X(rust.T)` lowered to the bare value; re-exports in `runtime/src/rust.rs`. Files: `constructs/rust/*`, `library/ouro_testlib_rust.ouro`, `tests/fixtures/rust/`. Check: `just test-construct rust && just grammar`.
14. `rust_call("m::f", ...)` typed from the enclosing function's return type (generics included), hidden `loc` parameter, error outside shipped modules. Files: `constructs/rust/*`, `driver/source/library.rs`, `tests/fixtures/rust/`. Check: `just test-construct rust`.
15. Rename compiler-known `web`, `orm`, `deps` to `legacy_web`, `legacy_orm`, `legacy_deps` everywhere (library table, resolver, fixtures, fmt, examples, serve test, guide, LSP tests). Check: `just ci`.
16. SQLite glue into named runtime functions in `runtime/src/orm*.rs`; legacy codegen calls them. Files: `runtime/src/{orm,orm_query}.rs`, `constructs/orm/{codegen,query_codegen,session}.rs`. Check: `just test-runtime && just fixtures orm`.
17. HTTP and dependency-scope glue into the runtime (request parsing, response writing, serve loop driven by an Ouro closure, path matching, listing decoders, `AppScope`); legacy codegen calls them. Files: `runtime/src/{server,web,scope}.rs`, `constructs/web/serve.rs`, `constructs/deps/codegen.rs`. Check: `just test-runtime && just fixtures web && just test-serve`.
18. `*xs` in list literals: parse, check, codegen, fmt, grammar, hover. Files: `constructs/lists/*`, `grammar.js`, `tests/fixtures/lists/pass/spread.ouro`, `tests/fmt/lists.*`. Check: `just test-construct lists && just grammar`.
19. Expression macros (decision 9). Files: `constructs/macros/{expand,encode}.rs`, `library/macros.ouro`, `tests/fixtures/macros/pass/expr_macros/`. Check: `just builtins && just test-construct macros`.
20. Reading compile-time lists (decision 11). Files: `constructs/macros/{expand,collect}.rs`, `tests/fixtures/macros/pass/collected_definition/`. Check: `just test-construct macros`.
21. New `deps` library: `Scope`, `dependency` macro; `scope=`, `lends`, `raises` readable via `definition`. Files: `library/deps.ouro`, `library.rs`, `builtins/`, `tests/fixtures/deps/pass/lib_*`. Check: `just builtins && just fixtures deps`.
22. New `orm`: `Database`, `Session`, `connect`, `begin`, `commit`, `rollback`, `transaction`, `create_tables` over `rust_call`; `model` macro (decision 10); `add`/`update` macros, `delete`; port write and model fixtures as `lib_*`; trap fixture for unloaded relationship. Check: `just builtins && just fixtures orm`.
23. ORM queries, conditions and running: `Query[T]`, `query`/`where` to SQL (optional filters, `and`/`or`, `in` subqueries, string methods, errors for what can't run in SQL); `all`, `first`, `count`, `exists`, `delete`. Files: `library/orm.ouro`, `library/orm_sql.ouro`, `tests/fixtures/orm/*/lib_query_*`. Check: `just builtins && just fixtures orm`.
24. ORM queries, the rest: `load` (JOINs), `select`, `order_by`/`.desc`, `limit`/`offset`, `update(field=...)`, `map` → `MappedQuery`; port remaining query fixtures. Check: `just builtins && just fixtures orm`.
25. New `web`: `Request`, `Response`, `Route`, `Router`, `handle`/`serve` as Ouro; `router` macro (prefixing, `routes=` with `*xs`, nested `.routes`, duplicate method+path, `names=`); `detail` macro. Files: `library/web.ouro`, `tests/fixtures/web/*/lib_router_*`. Check: `just builtins && just fixtures web`.
26. Request-scoped dependencies by name (decision 12): layers closest first, missing-name and wrong-type errors, `Request` built in, lenders cleaned up in reverse with `Outcome`, errors with `status` to responses, 422 on decode; port `deps` fixtures as `lib_*`. Check: `just builtins && just fixtures deps`.
27. App scope and guards: app-scoped deps at startup/shutdown, `serve` on the runtime loop, layered `guards=` outermost first; port guards fixtures to `tests/fixtures/web/*/lib_guard_*` and `tests/serve/app_lib.ouro`. Check: `just fixtures web && just test-serve`.
28. `ActionGroup` and `action`: `ActionGroup(model, load)` with collected `actions`, `.routes`, `ActionExecutionResponse`, `ActionUnavailable`, `ActionDisabled`, `Icon`; `action <n> on <group>:` (settings, `label` required, hooks `available`/`disabled`/`run`, object or top-level, check order, returned vs raised errors); `actions=` on `detail`. Check: `just builtins && just fixtures web`.
29. `listing`: `POST /lists/<name>` over a `Query`, `sort`/`search`/`filters` in SQL via runtime decoders, `Page[T]`, in-memory paging for `list[T]`, `query` input by parameter name, `actions=` per row; port `listing_*` fixtures. Files: `library/web.ouro`, `library/web_listing.ouro`. Check: `just builtins && just fixtures web`.
30. Port `examples/notes_api` and `tests/serve/app.ouro` to the new libraries. Check: `just test-examples && just test-serve`.
31. Rewrite `examples/chirp` in the new syntax (`model`, ORM macros, `dependency user` and guard, `ActionGroup`/`action`/`detail`/`listing`/`router`, app router); regenerate `expected.stdout`, update README. Check: `just test-examples`.
32. Rewrite the guide's "Web forms", "Models and sessions", "ORM queries", "Loading relationships" sections. Check: `just test-guide`.
33. Delete legacy fixtures and libraries (old-shape `tests/fixtures/{web,orm,deps,guards}`, legacy fmt cases, `legacy_*.ouro`); rename `lib_*` fixtures to plain names; rewrite `tests/fmt/{web,orm,orm_query,deps,guards}.*`. Check: `just fixtures && just test-fmt`.
34. Delete compiler-known code: `constructs/{web,orm,deps,guards}`, legacy json helpers, `DeclHead::Form`, resolver form words, per-endpoint error lists and LSP special cases, old grammar rules; update LSP tests and CLAUDE.md layout. Check: `just ci && just grammar`.
35. 2b docs: `decisions.md` (2b status, old sections superseded), `web-forms.md`, `serve.md`, `orm.md`, `architecture.md`, `judgment-calls.md`. Check: `just test-guide`.

## 3: posting

36. What `posting` needs from library macros: `def`s in a use's block may omit annotations; `module X implements C` may carry extra constants and refer to itself; `substitute(syntax, name, replacement)` in `macros.ouro`. Check: `just builtins && just test-construct contracts`.
37. `macro posting` in the ledger modules (fixtures' `ledger.ouro`, `examples/ledger`, `examples/orders`): reads `definition(PostingRule).methods`, requires `id`, emits `module X implements PostingRule[S]` and `descriptor = PostingDescriptor(id=..., rule=X)`; port posting fixtures. Check: `just fixtures contracts && just test-examples`.
38. Delete compiler `posting` (`DeclHead::Posting`, `HookCtx::Posting`, `posting_contract`, descriptor check and codegen, LSP describe, grammar); update `decisions.md`, `architecture.md`, guide "Contracts and catalogs". Check: `just ci && just grammar`.

## 4: primitive types

39. Operator contracts `Add`, `Sub`, `Mul`, `Div`, `Neg`, `Ord`, `Eq`, `Index`; operators on library records dispatch to them; test with a `rust.i64` record in `ouro_testlib_rust`. Check: `just test-construct operators`.
40. `Iterable[T]` (`def items(self) -> rust.Iter[T]`) drives `for` and comprehensions over library records. Check: `just test-construct control && just test-construct lists`.
41. Implicit std `core` and the known-names table (decision 14); move operator contracts and `Iterable` into it. Check: `just ci`.
42. Move each primitive into std Ouro, one commit each: `bool`, `int`, `float`, `str`, `list[T]` (record over `rust.T`, methods/operators/conversions over `rust_call`; remove that type's compiler tables and LSP builtin hover). Check: `just test-construct <strings|lists|operators> && just test-guide && just test-lsp`.
43. Dates as std Ouro in an implicit `dates` module over `rust_call`; compiler tables removed. Check: `just fixtures dates && just test-guide`.
44. Regex as std Ouro: `ouro_regex.full_match` over `rust_call("regex::full_match")`. Check: `just fixtures imports && just test-runtime regex`.
45. Json for primitives in Ouro: move `Json`, `JsonValue`, `Problems`, `Names` into `core` with hand-written hooks for bool, int, float, str, list, `T | None`, dates; `json` re-exports; delete the step-11 link table. Check: `just fixtures json && just ci`.
46. Step 4 docs: `decisions.md`, `architecture.md`, guide built-ins, CLAUDE.md, `judgment-calls.md`. Check: `just ci`.

## Out of scope

- `Hash`, dicts and sets.
- Inline Rust, and `rust.T`/`rust_call` in user code.
- `tuple` as a library type.
- `TestClient`, creating missing tables at startup, cache invalidation, API docs, agent tools.
- Matching on quoted patterns in macros.
- `Checked` as a derive or library contract.
