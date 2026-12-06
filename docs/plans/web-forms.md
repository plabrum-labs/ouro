# Plan: web forms (OURO-9)

**Goal.** Add a shipped `web` library with the `group`, `detail`, `listing` and `action` forms, checked at compile time. They are parsed once as a generic "form" declaration, so `model` (OURO-10) and `dependency` (OURO-11) can reuse it. Forms are exercised by fixtures that call `handle(router, Request(...))` and print the `Response`. There is no HTTP server.

**Already in place, so not redone:** DateTime (ouro-15), `record X(base)`, `Checked` and the checks library (16–18), and `Json` encode and strict decode with `ValidationError`, generic `Page`-style records and `Names.Camel` (19–20).

## Decisions (internal)

- AST: add `DeclHead::Form`, holding the head word as an `Ident` and the name as a dotted path (`posts.delete`). Settings reuse `Param` with a default and no type. A body is optional (`group` has none).
- The parser treats any top-level `<ident> <ident>[.<ident>](` as a form. Only resolve decides whether the word is a form. This follows `posting` (`resolve/imports.rs`) and `Checked`/`Json`: the word must come from the shipped `web` module, and importing it marks the import as used.
- New construct folder `compiler/src/constructs/web/`, with fixtures in `tests/fixtures/web/`. Runtime routing goes in `runtime/src/web.rs`.
- `group posts(...)` declares a top-level value of type `Group`. Codegen emits a Rust struct with `path` and a dispatch fn pointer. `handle` is a compiler-provided function exported by `web.ouro`, with prefix matching in the runtime.
- `web.ouro` holds `Request(method, path, body="")`, `Response(status, body)`, `Router(groups: list[Group], names: Names = Names.AsWritten)`, `Page[T] implements Json`, `ActionUnavailable` (403) and `ActionDisabled(reason)` (409), all `Json` with a `status` default.

## Design calls taken (recorded as JC-031 in judgment-calls.md)

- Forms are compiler-known and gated on an import from the shipped `web` module, like `posting`/`Json`. Libraries can't define forms in Ouro yet. The parser shape is generic.
- No HTTP server: the endpoints are reached through `handle(Router, Request) -> Response`. `serve()`, guards and the TestClient belong to OURO-11.
- A typed parameter that isn't `Json` (a dependency) is a compile error saying dependencies come with serve.md (OURO-11).
- `load` takes one id parameter: `int`, `str`, or a record wrapping one of them. A path segment that doesn't decode gives a 422 `ValidationError` with path `id`.
- A listing body returns an in-memory `list[T]`, and the form pages it (`limit` 1–200, default 25; `offset` ≥ 0). `filters`/`sort`/`search` are left to OURO-10, because they name model columns.
- Members must be declared in their group's module. An unmatched route is a 404 with an empty body.
- Returned and raised errors differ only in which list they're declared in. Rollback waits for the ORM and serve tickets.
- Wire names come from `Router.names` and apply to every decode and encode in `handle`.

## Steps

1. **Syntax.** `DeclHead::Form`, parser (dotted name, untyped and setting params, optional body), formatter. Files: `pipeline/ast/mod.rs`, `pipeline/parser/decls.rs`, `constructs/web/{mod,parse,fmt}.rs`, `pipeline/fmt/mod.rs`, `tests/fmt/web.{in,out}.ouro`. Check: `just compile`, `just test-construct web`.
2. **Library and resolve.** `driver/source/library/web.ouro` registered in `library.rs`. Form words importable only from `web`; unknown or unimported head word is an error; `group` binds a `Group` value; dotted member resolves to a group in the same module. Files: `driver/source/library.rs`, `pipeline/sema/resolve/{imports,mod}.rs`, `constructs/web/check.rs`. Check: `just test-construct web`.
3. **Checker**, every non-column check in web-forms.md: one object parameter, first, needs `load`, takes `load`'s return type; settings typed with earlier params in scope (`available: bool`, `disabled: str | None`); inputs, outputs, returned and raised errors are `Json`; raised errors have a `status` default; no duplicate member names; one unnamed detail/listing per group; dependency parameter is an error. Files: `constructs/web/check.rs`, `tests/fixtures/web/fail/*`. Check: `just test-construct web`.
4. **Codegen for detail and action**: decode path id and body under router names (422), `load` (its error's status), `available` (403), `disabled` (409), body. Record → 200, `None` → 204, error → its `status`. Group dispatch fn, `handle`, `runtime/src/web.rs`. Files: `constructs/web/codegen.rs`, `runtime/src/{web,lib}.rs`. Check: `just test-construct web`.
5. **Codegen for listing**: `POST <path>[/<name>]/query`, input under its parameter name, strict `limit`/`offset`, `Page[T]` with `total`/`has_more`. Pass fixtures for detail, actions (available/disabled/raised/returned errors), listings, Camel names. Files: `constructs/web/codegen.rs`, `tests/fixtures/web/pass/*`, `tests/fixtures/web/trap/*` if one applies. Check: `just test-construct web`.
6. **Tree-sitter** `form_declaration` rule and head-word highlights. Files: `editors/tree-sitter-ouro/grammar.js`, query files, regenerated parser. Check: `just grammar`, `just test-editors`.
7. **Language server**: hover on form word, member name (kind, endpoint path, signature), settings; go-to-definition from `posts.` to its `group`, from head word to `web.ouro`. Files: `constructs/web/lsp.rs`, `lsp/nav/{describe,hover}.rs`, `compiler/tests/lsp.rs`. Check: `just test-lsp`.
8. **Docs and example**: guide section with tested examples, decisions.md entry, web-forms.md status note (built vs moved to OURO-10/11), `examples/notes_api/`. Files: `docs/guide.md`, `docs/decisions.md`, `docs/web-forms.md`, `examples/`. Check: `just test-examples`, then `just ci`.

## Out of scope

- `filters`/`sort`/`search`, column validation and `Query[T]` (OURO-10, ORM).
- Dependencies, guards, transactions and rollback, logging refused calls, `serve()`, TestClient (OURO-11).
- Generic macros in Ouro for defining new forms.
- Everything under web-forms.md "Deferred": frontend metadata, OpenAPI, cursor paging, semantic search, soft delete, access levels, `load` default, async.
- The chirp example as written; it needs the ORM and serve.
