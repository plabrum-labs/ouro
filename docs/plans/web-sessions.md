# Plan: OURO-28, sessions in web forms and `load=` in the loading check

**Goal:** A form can take a `Session` parameter, which is never decoded from the request. `Router(database=...)` supplies the database, and each request that uses a session runs in one transaction that commits below status 400 and rolls back otherwise.
`load=` may be `(session, id)`. The relationships it loads are what the object has in each detail and action, including the `available=` and `disabled=` settings, and missing ones are compile errors.

## Decisions made

- Internal: `GroupInfo` gets `load_session: bool`. A helper `is_session_type(&Type)` in `orm/session.rs` is shared by the checker, codegen and LSP. Handlers get a `__db: Option<i64>` parameter, threaded through `__route` and `dispatch` from `router.database` in `handle`.
- Internal: a handler that uses a session puts its current body in a closure `(|| -> RESPONSE { ... })()`, so early `return`s (422, refusals, raised errors) still reach `ouro_rt::orm::request_end`. New runtime functions: `request_begin(db: Option<i64>, loc) -> i64` and `request_end(session, status, loc)`.
- Internal: no new syntax, so the parser, formatter and tree-sitter grammar don't change.
- (judgment call) `web.ouro` imports `from orm import Database, Session`, and `Router` gets `database: Database | None = None`. Every web program links SQLite; simpler than gating the import.
- (judgment call) Sessions are matched by type: a form parameter typed `orm.Session` is the request's session. Built in, not the `orm.session` dependency from serve.md, which stays with OURO-11.
- (judgment call) A form takes at most one `Session` parameter, in any position after the object. A second one is an error. Listings may take one too.
- (judgment call) A transaction starts only for an endpoint that uses a session: a `Session` parameter, or a group whose `load` takes one.
- (judgment call) The transaction starts before decoding. A 422 rolls back an empty transaction.
- (judgment call) Commit when the status is below 400. Roll back on every 4xx and 5xx.
- (judgment call) Runtime traps: endpoint uses a session but `Router.database` is `None`; database already has an open session (existing `begin` trap); COMMIT fails.
- (judgment call) `load=` takes `(id)` or `(Session, id)`, session first. Any other two-parameter shape is an error.
- (judgment call) In a not-loaded error for a form, the primary span is the read inside the detail or action; a label on `load=` says "these `Post` rows come from `dao.get_post`"; the help points at the query in that function.
- (judgment call) A `load=` that isn't a named function gets the walker's existing state for a call through a function value.

## Steps

1. **Library and runtime.** `web.ouro`: import `Database`, `Session` from `orm`; add `Router.database`. `runtime/src/orm.rs`: `request_begin`, `request_end`, unit tests in `orm_tests.rs`. Check: `just compile`, `just test-runtime orm`, `just test-construct web`.
2. **Checker.** In `form_signature`, a `Session` parameter skips the `Json` check; a second one is an error. `load_info` accepts `(Session, id)`, sets `load_session`, new wording for its two-parameter error. Update `DEPENDENCY_NOTE`. Fail fixtures `session_twice`, `load_session_not_first`; refresh `load_two_parameters.stderr`, `dependency_parameter.stderr`. Files: `constructs/web/forms.rs`, `constructs/orm/session.rs`, `tests/fixtures/web/fail/*`. Check: `just test-construct web`.
3. **Codegen.** `__db` through `HANDLER_PARAMS`, `__route`, `dispatch`, `web_handle`. `web_inputs`/`web_listing` skip `Session` parameters. Bind the `Session` from the handle; call `load` with `(session, id)` when `load_session`. Wrap the body in the closure plus `request_begin`/`request_end`. File: `constructs/web/codegen.rs`. Check: `just compile`, `just test-construct web`.
4. **Runtime fixtures.** `web/pass/session_detail_action` (200 write visible to later GET; 409 and raised 404 roll back), `web/pass/session_listing`, `web/trap/no_database`. Check: `just test-construct web`.
5. **Load analysis.** `Walker::function` (`loads.rs`) walks setting defaults of `detail` and `action` decls. In `round` (`loads_summary.rs`), give every detail and action with an object parameter the state its group's `load` returns, `via` set to the `load=` span and callee; check parameter-0 reads with `check_read`. Fixtures `web/fail/not_loaded_detail`, `not_loaded_available`, `not_loaded_via_call`, `web/pass/load_counts`. Check: `just test-construct web`, `just test-construct orm`.
6. **Language server.** Hover on `load` shows `fn(Session, PostId) -> Post`; member hover marks the session parameter "the request's session, not decoded". Tests in `compiler/tests/lsp.rs`. Check: `just test-lsp`.
7. **Docs.** `docs/decisions.md` (Web forms; ORM relationship loading), `docs/orm.md`, `docs/web-forms.md`, `docs/guide.md` ("Sessions in forms", tested), `docs/judgment-calls.md` (the judgment calls above), doc comments in `constructs/web/mod.rs` and `codegen.rs`. Check: `just test-guide`, `just test-examples`, `just ci`.

## Out of scope

- Listing over `Query[T]`, SQL paging and `sort=` (OURO-29); `search=` (OURO-30); `filters=` (OURO-31).
- General dependencies, guards, `serve()`, TestClient, the `orm.session` dependency (OURO-11).
- Dependency scopes, nested or savepoint transactions; rollback on trap.
