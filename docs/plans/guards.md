# Plan: OURO-33, layered guards and per-endpoint error lists

**Goal:** Add `guards=` on the Router, a group and a member. Guards add up from the outside in, their parameters are injected through the OURO-32 resolver, and they return `None`. Add `Request.header()`/`bearer()` and make `Request` a built-in dependency.
The compiler works out each endpoint's error list and the LSP shows it when you hover a member.

**Decisions** (record as JC-058 onward)
1. **Typing the lists.** `web.ouro` gets `record Guard: _id: int`, and the Router gets `guards: list[Guard] = []`. Like `dependencies=`, a `guards=` list must be a literal list of top-level `def` names. The checker types it as `list[Guard]`, and codegen emits `Guard(_id=<FuncId>)`.
2. **What a guard is.** It must return `None`, have every parameter typed, and have no defaults. Every parameter is injected, `Json` ones included, so a guard never reads the body. What it raises must implement `Json` and have a `status` (the same check as form `raises`).
3. **Order.** Decode (422), then guards (Router's, group's, member's, each in list order), then `load`, `available=`, `disabled=`, the body. This follows web-forms.md:183. Dependencies are still made on first need, and guards' needs now come before `load`'s. A guard that raises gives cleanup `Outcome.Failed`.
4. **Repeats.** A guard listed at more than one layer runs once, at the outermost place. This is not an error.
5. **`Request` comes from `web`.** It acts as an outermost provider below the Router layer, so a listed dependency that returns `Request` replaces it. Handlers get the `Request` value. Asking for `Request` from an app-scoped dependency gives the existing "app needs request" error.
6. **Headers.** `Request` gains `headers: list[tuple[str, str]] = []`. `header(name)` matches the name ignoring case and returns the first value or `None`. `bearer()` splits `Authorization` on spaces, checks that the scheme is `bearer` ignoring case, and returns the token or `None`. Both are written in Ouro in `web.ouro`. If `split`, `.lower()` and indexing don't cover it, they use a runtime helper instead.
7. **What goes in the error list.**
   - `ValidationError` 422, if the member decodes input.
   - What its guards raise, what its request-scoped plan dependencies raise, and what `load` raises.
   - `ActionUnavailable` 403 and `ActionDisabled` 409, if `available=` or `disabled=` is set.
   - What the handler raises, plus error records in its return union that have a `status`.
   - The unmatched-route 404 and the 500 are left out.
   - The list is deduplicated across Router sites and sorted by status, then name.
8. **Where the code goes.** A new construct folder `compiler/src/constructs/guards/`, with fixtures in `tests/fixtures/guards/`. Layers and resolution stay in `deps/` and get hooks.
9. **`available=` and `disabled=`.** They are already enforced (web/codegen.rs:444-463), so only fixtures cover them here.

**Steps**
1. **`Request` and headers.**
   - Edit `compiler/src/driver/source/library/web.ouro`: add `headers`, `header`, `bearer`, `record Guard`, and `Router.guards`.
   - Pass the request through `handle` → `dispatch` → `route__*` → handlers: `HANDLER_PARAMS` and `web_handle` in `constructs/web/codegen.rs`.
   - Check: `just compile`, `just test-construct web`.
2. **`Request` as a dependency (decision 5).**
   - Change `walk_param` and `Layers` in `constructs/deps/resolve.rs`, and the scope check there.
   - In `constructs/deps/codegen.rs`, make `web_dependencies` and `provider_of` pass `__request.clone()` when nothing in the plan provides `Request`.
   - Check: `just test-construct deps`.
3. **Checking guards.**
   - Create `constructs/guards/{mod.rs,check.rs}`: `guard_list` (modeled on `dependency_list`) and the decision 2 rules.
   - Accept `guards=` on groups and members (`constructs/web/forms.rs`: `group_info`, `form_decl` allowed lists).
   - Read the Router's `guards=` in `router_site` (`constructs/deps/layers.rs`, called from `pipeline/sema/checker/calls.rs`). Add the guard lists to `DepInfo` and the `Guard` type lookup to `resolve/imports.rs`.
   - Check: `just compile`, `just test-construct guards`.
4. **Resolution.**
   - In `resolve.rs`, build the guard chain for each (site, member) as Router, group, member, deduplicated (decision 4). Store it in `DepInfo.guards`.
   - Walk each guard's parameters before `load`'s. Add `Asker::Guard` so that "nothing provides X" names the guard.
   - Check: `just test-construct deps`, `just test-construct guards`.
5. **Codegen.**
   - Create `constructs/guards/codegen.rs`: inside the inner closure of `web_dependencies`, call the chain's guards before `load` (`web_run`). A raise goes to `__fail`.
   - Emit `Guard(_id)` for the names in `guards=` lists (`pipeline/codegen/exprs.rs`, beside `dependency_ref`).
   - Check: `just test-construct guards`, `just test-construct web`.
6. **Error list and language server.**
   - Create `constructs/guards/errors.rs`: compute decision 7 into `DepInfo.errors` in the checker.
   - Add an "Errors" section and a "Guards" line to the member hover (`member_hover` in `constructs/web/lsp.rs`).
   - Create `constructs/guards/lsp.rs`: hover for the `guards` setting, and notes on guard parameters saying what provides them. Add keyword docs in `compiler/src/lsp/builtins`.
   - Add cases to `compiler/tests/lsp.rs`.
   - Check: `just test-lsp`.
7. **Formatter, grammar and fixtures.** No new syntax, so the formatter and tree-sitter grammar are only confirmed.
   - Add `tests/fmt/guards.{in,out}.ouro` (long `guards=` lists) and a corpus case in `editors/tree-sitter-ouro/test/corpus/declarations.txt`.
   - `tests/fixtures/guards/pass`:
     - `layered_order` (prints Router, group, member)
     - `bearer_me` (the chirp auth shape, with `header` and `bearer`)
     - `guard_refuses_401`
     - `guard_before_load`
     - `cleanup_failed_on_guard`
     - `once_when_repeated`
     - `available_disabled_enforced`
   - `tests/fixtures/guards/fail`:
     - `returns_value`
     - `untyped_param`
     - `raise_without_status`
     - `list_not_literal`
     - `not_a_function`
     - `missing_dependency_in_guard`
   - Check: `just test-construct guards`, `just test-fmt`, `just test-editors`.
8. **Docs and judgment calls.**
   - Add a "Guards" section to `docs/decisions.md`.
   - Add guards and headers to `docs/guide.md`, replacing the "not built yet" line at 1790.
   - Update the status line in `docs/serve.md`, the `access=`/guards notes in `docs/web-forms.md`, and the handler lowering in `docs/architecture.md`.
   - Write the doc comments in `constructs/guards/mod.rs` and `constructs/web/mod.rs`.
   - Append JC-058 onward to `docs/judgment-calls.md` from decisions 1–9.
   - Check: `just ci`.

**Out of scope**
- App-scope startup and shutdown, app-scoped `lends`, `serve` and the HTTP server (OURO-34).
- `TestClient`, its `dependencies=` override layer, and the full chirp example (OURO-35).
- A per-request `opt` for guards, middleware, CORS and login (Deferred in serve.md).
- Exposing the error list outside the LSP (OpenAPI, the test client).
