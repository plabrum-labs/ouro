# Plan: dependencies and request-scoped injection (OURO-32)

**Goal:** Add the `deps` module (`dependency`, `Scope`, `Dependency`) and `dependencies=` on Router, group and member. Members get dependencies by type, created per request and cleaned up in reverse order with `Outcome`. `orm.database` and `orm.session` replace JC-038's built-in Session rule and `Router.database`, with compile errors for missing, duplicate and looping dependencies.

**Decisions you made** (record as JC-042 onward)
1. Where the Router layer comes from: read it at runtime or from source? Choice: from source. `Router(...)` takes `dependencies=` only as a literal list of dependency names. The compiler numbers each `Router(...)` call and stores the number in a field it fills itself, `_site: int`. Handlers are generated once per (call site, member), and `handle` dispatches on `_site`.
2. Type of a dependency name used as a value: choice `deps.Dependency`, a record with a compiler-set `_id`, so the lists type-check.
3. Which form parameters are dependencies? Choice: a parameter whose type implements `Json` is decoded from the request. Any other typed parameter is a dependency. The "at most one `Session`" error goes. Two parameters of the same type get the same value.
4. When dependencies are created: the compiler works out each member's set ahead of time. They are created after decoding (so a 404 or 422 creates nothing), in first-need order: `load`'s needs, then the handler's, depth-first. Each lending dependency's closure holds the next one, so cleanup runs in reverse.
5. Which `Outcome` cleanup gets: `Failed` if a dependency, `load` or the handler raised; `Ok` for a returned error record. This replaces JC-038's "roll back at 400 and above". A commit that fails stays a runtime trap.
6. App scope before OURO-34: an app-scoped dependency is created on the first request that needs it and cached in a generated `thread_local!` for the life of the process. If it raises while being created, the program traps. An app-scoped dependency that lends is an error until OURO-34 adds shutdown. An app-scoped dependency that needs a request-scoped one is an error too, since otherwise the cached value would keep the first request's.
7. `orm.database` doesn't lend for now (`return connect(url.value)`). The runtime's `connect` gives back the already-open connection for a path, so `main`'s `connect(":memory:")` and `create_tables` share a database with the app.
8. `load=` becomes "dependency parameters, then the id last", in place of `(session, id)`. `GroupInfo.load_session` becomes `load_deps: Vec<Type>`.
9. Where errors go: a missing dependency is reported on the parameter that asks for it (in the member, `load` or a dependency), with labels along the chain and a label on the Router call. A duplicate is reported on the second list entry. A loop is reported on the dependency that closes it, with the chain in a note. Each Router call is checked against the groups in its `groups=` list if that's a literal, otherwise against every group.
10. Errors a request-scoped dependency raises must implement `Json` and have a `status`, using the same check as form `raises`, because they become responses.
11. New construct folder `compiler/src/constructs/deps/`, with fixtures in `tests/fixtures/deps/`. `scope=` defaults to `Scope.Request` and has to be written as `Scope.App` or `Scope.Request`.

**Steps**
1. **Library and syntax.** Add `library/deps.ouro` with `enum Scope`, `record Dependency` and a header comment, and register it in `compiler/src/driver/source/library.rs`. Allow importing the `dependency` form word only from `deps`, in `pipeline/sema/resolve/imports.rs`, with `DEPENDENCY_WORD` in `constructs/deps/mod.rs`. In `orm.ouro`, import from `deps` and add `record DatabaseUrl(str)` plus the `database` and `session` dependencies (`session` does `return transaction(db)`). In `web.ouro`, the Router drops `database` and gains `dependencies: list[Dependency] = []` and `_site: int = 0`. Accept `lends` after a form's return type (`constructs/web/parse.rs` via `lends_kw`, `constructs/web/fmt.rs`, `optional('lends')` in `editors/tree-sitter-ouro/grammar.js`, then `just grammar`). Make `connect` reuse an open path in `runtime/src/orm.rs`. Check: `just compile`, `just test-construct lending`.
2. **Checking a `dependency` declaration** (`constructs/deps/check.rs`, called from `form_signatures` in `constructs/web/forms.rs`). Every parameter is typed, the return type is required, `scope=` is the only setting, and `lends` is allowed only for request scope. Request-scoped `raises` must be `Json` with a `status`. The body goes through the normal function and lending rules, the docstring is the description, and the name's value has type `Dependency`. Check: `just compile`, `just test-construct deps`.
3. **Layers and parameters** (`constructs/web/forms.rs`, new `constructs/deps/layers.rs`). Accept `dependencies=` on groups and members and read the Router's `dependencies=` and `groups=` from the call. Sort parameters as in decision 3. Generalize `load=` as in decision 8, including `constructs/orm/loads.rs`. Remove `DEPENDENCY_NOTE` and the Session-only rules that use `constructs/orm/session.rs::is_session_type`. Check: `just test-construct web`.
4. **Resolution** (`constructs/deps/resolve.rs`). For each (call site, member), apply Router, then group, then member, with the closest layer winning. A dependency's own needs come from the member's set. Report duplicates, missing dependencies, loops, and app-scoped dependencies that need request-scoped ones, then store a creation plan per (site, member) in `Typed`, next to `typed.groups`. Check: `just test-construct deps`.
5. **Codegen** (`constructs/deps/codegen.rs`, `constructs/web/codegen.rs`).
   - Lower dependencies as functions, with lending ones going through `lending_decl`.
   - Handlers are made per site. They decode the request, then nest the dependency calls and `with`-style closures in plan order. The response is kept in an outer `Option`, and the borrower returns `Err` when something raised, so cleanup gets `Failed`.
   - Cache app-scoped values (decision 6) and fill `_site` when a `Router(...)` is built.
   - `dispatch`, `route__*` and `HANDLER_PARAMS` take the site instead of `__db`.
   - Delete `web_session_open` and `web_session_close`, and `request_begin` and `request_end` from `runtime/src/orm.rs`.
   
   Check: `just test-construct web`, `just test-construct deps`.
6. **Language server and formatter.** In `constructs/deps/lsp.rs`, hover for the `dependency` word, a dependency's provided type and scope, and what a form's dependency parameter comes from. That replaces the session note in `constructs/web/lsp.rs`, with the keyword docs in `compiler/src/lsp/builtins`. Add cases to `compiler/tests/lsp.rs`, `tests/fmt/deps.{in,out}.ouro` and the tree-sitter corpus test. Check: `just test-lsp`, `just test-editors`, `just test-fmt`.
7. **Fixtures and docs.**
   - `tests/fixtures/deps/pass`: closest layer wins, nested cleanup order printing `Outcome`, commit and rollback via `orm.session`, an app-scoped dependency created once, one value shared within a request, a returned error still committing.
   - `tests/fixtures/deps/fail`: missing, duplicate, loop, app needing request, app that lends, raise without a status, a Router list that isn't a literal, a bad `scope=`.
   - Move `web/pass/{session_*,listing_*,load_counts}` and the `guide.md` examples to `dependencies=[url, database, session]`. Delete or rewrite `web/fail/{dependency_parameter,load_session_not_first,...}`.
   - Write a "Dependencies" section in `docs/decisions.md` and guide sections, update the status line in `docs/serve.md`, the notes in `docs/web-forms.md` and `docs/orm.md`, the lowering in `docs/architecture.md`, and the doc comments in `constructs/web/mod.rs` and `constructs/deps/mod.rs`.
   
   Check: `just test-construct deps`, `just test-construct web`, `just test-examples`.
8. **Judgment calls.** Write JC-042 onward in `docs/judgment-calls.md` from the decisions above, and mark which parts of JC-038 they replace (the Session-by-type rule, commit below 400, `Router.database`, `(session, id)`). Check: `just ci`.

**Out of scope**
- Guards, `guards=`, and per-endpoint error lists (OURO-33).
- App-scoped dependencies that lend, startup and shutdown cleanup, `serve`, and `orm.database` disconnecting (OURO-34).
- `Request.header` and `bearer`, and `Request` as a dependency (OURO-34).
- `TestClient`, its extra `dependencies=` layer, and the chirp example (OURO-35).
