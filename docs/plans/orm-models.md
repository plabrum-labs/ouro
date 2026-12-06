# Plan: ORM models, sessions and writes (OURO-24)

**Goal:** an `orm` library module with `model` as a compiler-known form, `Database`, `Session`, `transaction`, table creation and `session.add/update/delete`, stored in SQLite. Every part goes through parser, checker, codegen, formatter, tree-sitter grammar and language server, in `compiler/src/constructs/orm/`, with fixtures in `tests/fixtures/orm/`.

Design source: `docs/orm.md` sections Models, Sessions, Writes, Compile-time checks.

## Decisions

- `model` reuses `DeclHead::Form`. When the parser sees head word `model` it reads the body as record fields. Only setting: `table="..."`, required, a string literal. Resolve allows `model` only when imported from the shipped `orm` module, like `web` (`is_form_word`, `resolve/imports.rs`).
- A model is a nominal, immutable record type. `id: UserId` also declares `UserId` as `record UserId(int)` in the model's module, importable from other modules.
- `orm.ouro` holds `record Database: handle: int`, `record Session: handle: int`, stub functions with compiler-written bodies (`connect`, `begin`, `commit`, `rollback`, `create_tables`), and `transaction` written in Ouro as in decisions.md "Lending and cleanup". Follows `web.ouro`.
- `runtime/src/orm.rs` keeps a thread-local registry of `rusqlite::Connection`s by handle.
- (judgment call) `rusqlite` with `bundled` behind a cargo feature `orm` of the runtime crate; the generated manifest turns it on only when the program imports `orm`.
- (judgment call) `connect(path: str) -> Database`; `":memory:"` works. `PRAGMA foreign_keys = ON` always.
- (judgment call) `create_tables(db)` runs `CREATE TABLE IF NOT EXISTS` for every model in the program, in declaration order. No CLI dev command.
- (judgment call) Columns per docs/orm.md: `id INTEGER PRIMARY KEY` (no AUTOINCREMENT). `DateTime`/`Date` as ISO text, `bool` as 0/1, enums by variant name (payload-free enums only). Any other field type is a compile error at the field.
- (judgment call) Relationship `author: User` becomes record field `author_id: UserId`; `User | None` becomes `UserId | None`. Reading `post.author` is an error: "`author` is not loaded; relationships are loaded by queries".
- (judgment call) Model compile errors: no `id`; `id` with a default; id type name already taken; two models sharing an id type; duplicate table name; field clashing with a derived `<rel>_id`; unknown setting; constructing a model directly (`User(...)`). A model doesn't implement `Json`.
- (judgment call) `session.add(Model, ...)` errors: missing required field, `id=`, unknown field, wrong type, `author=` (hint: set it by id, `author_id=`). `session.update(row, ...)`: same minus required check, plus error when no fields given. `session.delete(row)` returns `None`.
- (judgment call) Runtime failures trap with a message: SQLite errors (constraint, foreign key, unopenable file), `update`/`delete` on a missing row, nested `transaction` on the same `Database`.
- (judgment call) Defaults evaluated in Ouro at `add` time (`now()` read once per insert). Insert is `INSERT ... RETURNING *`.

## Steps

1. **Syntax.** Parse `model` head word with a record-field body; format it. Tree-sitter `model_declaration` (reusing `record_body`), highlights, regenerated parser. Files: `constructs/orm/{mod,parse,fmt}.rs`, `constructs/mod.rs`, `pipeline/parser/decls.rs`, `pipeline/fmt/mod.rs`, `tests/fmt/orm.{in,out}.ouro`, `editors/tree-sitter-ouro/`. Check: `just compile`, `just test-construct orm`, `just grammar`, `just test-editors`.
2. **Library and resolve.** `library/orm.ouro`, registered in `library.rs`. `model` only from `orm`. A model binds the model type and its id type. Files: `driver/source/library.rs`, `driver/source/library/orm.ouro`, `pipeline/sema/resolve/{imports,mod,names}.rs`, `driver/source/tests.rs`. Check: `just test-construct orm`.
3. **Model checker.** Lower each model to a record type plus id type with the relationship mapping; all model-declaration checks and the "not loaded" error; fail fixtures. Files: `constructs/orm/{check,model}.rs`, `pipeline/sema/{types,typed}.rs` if hooks needed, `tests/fixtures/orm/fail/*`. Check: `just test-construct orm`.
4. **Session method checker.** `add`, `update`, `delete` as compiler-known methods on `Session`; model name in value position only as first argument of `add`; fail fixtures for every rule. Files: `constructs/orm/session.rs`, method-call dispatch in `pipeline/sema/checker`, `tests/fixtures/orm/fail/*`. Check: `just test-construct orm`.
5. **Runtime.** `orm` feature and `rusqlite` dependency; `runtime/src/orm.rs`: registry, connect, begin/commit/rollback, exec, insert_returning with typed values, traps with messages, unit tests. Generated manifest enables the feature when `orm` is imported. Files: `runtime/Cargo.toml`, `runtime/src/{orm,orm_tests,lib}.rs`, `compiler/src/driver/build/mod.rs`. Check: `just compile`, `just test-runtime orm`.
6. **Codegen.** Model and id structs, `create_tables` DDL, bodies of `connect/begin/commit/rollback`, lowering of `add` (kwargs, defaults, INSERT RETURNING), `update` (UPDATE ... WHERE id=?, new row, missing row traps), `delete`. Pass fixtures: create/add/update/delete; defaults with `now()`, bool/enum/date round-trips; relationship and optional relationship; commit across two transactions; rollback when the `with` block raises. Trap fixtures: foreign key violation, update after delete, nested transaction. Files: `constructs/orm/codegen.rs`, `pipeline/codegen/mod.rs`, `tests/fixtures/orm/{pass,trap}/*`. Check: `just test-construct orm`.
7. **Language server.** Hover on `model`, model name (table and columns), id type, relationship field (column and foreign key), `session.add/update/delete` signatures. Go-to-definition from model or id type to its declaration, and from `model` to `orm.ouro`. Files: `constructs/orm/lsp.rs`, `lsp/nav/{describe,hover,mod}.rs`, `lsp/builtins.rs`, `compiler/tests/lsp.rs`. Check: `just test-lsp`.
8. **Docs.** Guide section with tested examples; "ORM models and writes" section in `docs/decisions.md` pointing to JC-035; status note in `docs/orm.md`; `## JC-035: ORM models, sessions and writes (OURO-24)` in `docs/judgment-calls.md` in JC-034's format, listing every judgment call above. Check: `just test-guide`.

## Out of scope

- `session.query`, `Query[T]`, conditions to SQL, query-level update/delete (OURO-25).
- Loading relationships and load tracking.
- `listing` filters/sort/search on model columns.
- `orm.session` dependency, `serve`, request-scoped transactions (OURO-11).
- Migrations, unique constraints, indexes, raw SQL, non-SQLite databases.
- Library-defined forms in Ouro.
- The chirp example app.
