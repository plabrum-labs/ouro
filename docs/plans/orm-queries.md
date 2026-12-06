# Plan: ORM queries compiled to SQL (OURO-25)

**Goal:** `session.query(Model)` returns a `Query[T]` with building methods (`where`, `order_by`, `limit`, `offset`, `select`) and running methods (`all`, `first`, `count`, `exists`, `update`, `delete`). SQL text is fixed at compile time with `?` placeholders. Columns reachable through relationship joins, `in` takes a list or a subquery, unknown columns or expressions SQL can't express are compile errors. Code in `compiler/src/constructs/orm/`, fixtures in `tests/fixtures/orm/`.

Design source: `docs/orm.md` sections Queries (and subsections), Compile-time checks.

## Decisions

- No new syntax. `Query[T]`, method chains, `.desc`, `in` and `is None` already parse and format, so parser, formatter and tree-sitter grammar don't change. A `tests/fmt/orm_query` case confirms multi-line query chains format correctly.
- `orm.ouro` declares `record Query[T]` with a hidden field `_rows: list[T]` so the type parameter counts as used. In Rust it becomes an alias for `ouro_rt::orm::Query<T>` (with `PhantomData<T>` and the traits generated records derive). Building a `Query` or reading its fields is a compile error.
- `query` becomes a fourth `SessionOp`; first argument is a model name, like `add`. Query methods get `CallKind::Query(QueryOp, model)`. Column references go in a new `typed.columns` table (span to model, relationship path, field). `constructs/orm/sql.rs` is one walk used by the checker for errors and by codegen for output.
- A part of an expression that uses no column is ordinary Ouro: evaluated and sent as a placeholder value. Inside `and`/`or`, a column-free part short-circuits at runtime and a dropped clause becomes `1` or `0`. The right side of `or` is generated inside an else branch, so existing narrowing (`author is None or ...`) works.
- (judgment call) Placeholders are plain `?` in order of appearance; a reused value is sent twice.
- (judgment call) `col == v` with `v` optional becomes `IS ?`, `!=` becomes `IS NOT ?`. String `+` becomes `||`.
- (judgment call) `.contains(s)` → `instr(x, ?) > 0`; `.startswith`/`.endswith` via `substr`/`length` (true for empty `s`); `.lower()` → `lower(x)`; `len(x)` → `length(x)`. Case-sensitive, as in Ouro.
- (judgment call) `x in []` → `0`, `not in []` → `1`. `x in list` → `IN (?, ?, ...)` built at runtime.
- (judgment call) A condition may name only the query's own model or columns reached from it through relationships. Other models are an error, and so is a subquery referring to the outer query.
- (judgment call) Each relationship path adds one join, alias `<table>_<field>` per hop (`posts_author`). Optional relationship → `LEFT JOIN`. A path used several times is joined once. Multi-hop paths allowed.
- (judgment call) `order_by` arguments are column expressions, optionally ending in `.desc`. A later `order_by` replaces the earlier one. No `.asc`.
- (judgment call) `limit`/`offset` take any `int` expression, sent as a placeholder. A negative value traps with a message.
- (judgment call) `select` takes exactly one column expression and returns `Query[ColType]`. After `select` only `all`, `first`, `count`, `exists` and use inside `in` are allowed; anything else: "call `.select` last".
- (judgment call) `first` adds `LIMIT 1` after any offset. `count` is `SELECT COUNT(*) FROM (...)` (respects limit/offset). `exists` is `SELECT EXISTS(...)`.
- (judgment call) Query-level `update`/`delete` run as one statement `... WHERE id IN (SELECT <t>.id FROM ... joins/where/order/limit)`. `update` needs at least one field; values may use the model's own columns (`Post.like_count + 1`); rejects `id`, unknown fields and relationship names; returns `int`. `delete` returns `int`.
- (judgment call) A column used outside a query method: "`Post.text` is a column; columns can only be used inside query methods". A call with no SQL form: "can't run `f(...)` in the database". `/`, `%` and other methods also have no SQL form.

## Steps

1. **Types and entry point.** `Query[T]` in `orm.ouro`, not buildable or readable directly. `SessionOp::Query`. Type column references (`Model.field`, relationship paths, `.desc`) only inside query method arguments; column-outside-a-query error elsewhere. fmt case. Files: `driver/source/library/orm.ouro`, `constructs/orm/{session,columns,mod}.rs`, `pipeline/sema/{typed.rs,checker/calls.rs}`, `tests/fmt/orm_query.{in,out}.ouro`, `tests/fixtures/orm/fail/query_*`. Check: `just compile`, `just test-construct orm`.
2. **Checking queries.** `constructs/orm/query.rs`: every building and running method, argument types, select-last rule, update fields. `sql.rs`: classifying walk for conditions with all errors (unknown column, wrong types, foreign model, correlated subquery, no SQL form). One fail fixture per rule. Files: `constructs/orm/{query,sql}.rs`, `pipeline/sema/checker/calls.rs`, `tests/fixtures/orm/fail/*`. Check: `just test-construct orm`.
3. **Runtime.** `runtime/src/orm.rs`: `Query<T>` (session, table, columns, joins, where fragments with values, order, limit, offset), `Frag { sql, params }`, builders, `query_rows`, `query_count`, `query_exists`, `query_update`, `query_delete`, negative limit/offset trap. Unit tests. Files: `runtime/src/{orm,orm_tests}.rs`. Check: `just test-runtime orm`.
4. **Codegen for conditions and running.** `Query` type alias. Lower `session.query`, `where` (placeholders, short-circuits, `IS`, string methods, `in` with a list), `order_by`, `limit`, `offset`, `all`, `first`, `count`, `exists`. Pass fixtures: filters, optional filters, paging, ordering, strings, `None`, enums, dates; trap fixture for negative limit. Files: `constructs/orm/{codegen,query_codegen}.rs`, `pipeline/codegen/{mod,exprs}.rs`, `tests/fixtures/orm/{pass,trap}/*`. Check: `just test-construct orm`.
5. **Joins, select, subqueries and writes.** Relationship joins (aliases, `LEFT JOIN` for optional, multi-hop, no duplicates) in `where` and `order_by`. `select`, `in` with a subquery, query-level `update` (column-using values) and `delete`. Pass fixtures from the chirp DAO (following feed, `like` with `like_count + 1`, `unfollow`, `follower_count`, `is_liked`). Files: `constructs/orm/{sql,query_codegen}.rs`, `runtime/src/orm.rs`, `tests/fixtures/orm/pass/*`. Check: `just test-construct orm`, `just test-runtime orm`.
6. **Language server.** Hover on query methods (signature and SQL shape), on a column inside a query (SQL column, type, join). Go-to-definition from a column to the model field and from `Query` to `orm.ouro`. Method completion and builtins cover `Query`. Files: `constructs/orm/lsp.rs`, `lsp/nav/{describe,hover,mod}.rs`, `lsp/builtins.rs`, `compiler/tests/lsp.rs`. Check: `just test-lsp`.
7. **Grammar check.** Confirm the tree-sitter grammar parses query chains (no grammar change), add them to the editor corpus. Files: `editors/tree-sitter-ouro/test/corpus/orm.txt`. Check: `just grammar`, `just test-editors`.
8. **Docs.** Guide section "ORM queries" with tested examples; "ORM queries" section in `docs/decisions.md` pointing to JC-036; status note and "built differs" list in `docs/orm.md`; `## JC-036: ORM queries (OURO-25)` in `docs/judgment-calls.md` in JC-035's format listing every judgment call above; update doc comment in `constructs/orm/mod.rs`. Check: `just test-guide`.

## Out of scope

- `.load`, relationship loading, load tracking and "not loaded" errors (OURO-26).
- `listing` sort/search/filters on query columns, `orm.session` for requests (OURO-11).
- Aggregates other than `count`, `GROUP BY`, aliased self-joins, raw SQL.
- Migrations, unique constraints, indexes, non-SQLite databases.
- The chirp example app.
