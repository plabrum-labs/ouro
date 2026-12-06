# Plan: ORM relationship loading (OURO-26)

**Goal:** `.load(Post.author)` and `.load(Post.author.team)` become a JOIN, or a LEFT JOIN when a step is optional, and fill the relationship so `post.author` reads as `User` (or `User | None`). A new pass after the checker works out which relationships each function reads and which each value has loaded. Reading one that isn't loaded is a compile error naming where it's read and where the value came from. Code in `compiler/src/constructs/orm/`, fixtures in `tests/fixtures/orm/`.

Design source: `docs/orm.md` section "Loading relationships" and its subsection "Not loaded is a compile error".

## Decisions

- No new syntax. `.load` is an ordinary method call and paths are column refs, so the parser, formatter and tree-sitter grammar don't change. A corpus entry and a fmt case confirm this.
- (judgment call) `.load(path, ...)` takes one or more paths, and every step must be a relationship. A plain column is an error ("`Post.text` is a column; `.load` takes relationships"). It reuses OURO-25's join aliases and LEFT JOIN rule, so a load and a `where` on the same path share one join.
- (judgment call) `.load` is a building method and must come before `select`. `count`, `exists`, `update`, `delete` and `select` keep the joins but don't read the loaded columns.
- Loaded rows are stored in hidden struct slots: `__author: ::ouro_rt::orm::Loaded<User>` (`Option<Box<T>>`), ignored by `PartialEq` and not printed. The Box handles self-references such as `reply_to: Post | None`.
- A generated decoder per model, `__orm_decode_<Model>(row, loads)`, reads the model's own columns and then each loaded relationship in declaration order, recursively. A NULL joined id gives `None`. The runtime `Query` holds a load tree that adds the SELECT columns in the same order, so a query built in one function and run in another decodes correctly.
- Reading `post.author` is typed in the checker as the target model (optional if the relationship is), recorded in `typed.relation_reads: HashMap<Span, (DefId, String)>`. The old checker "not loaded" error goes; the analysis reports it. The note "the id is there: read `author_id`" stays.
- (judgment call) The analysis follows loads through bindings, `if`/`match` merges (only what both branches load counts), loops (body walked twice, then merged), lists, list literals, `append`, `for`, indexing, list methods (`filter`, `map`, `sorted`, `first`, ...), lambdas (walked inline with the element's loads), optional narrowing, function calls and returns, and reading a loaded relationship (a loaded `post.author` carries the loads below `author`).
- (judgment call) Values from record fields, dicts and globals count as having nothing loaded, and the error says where the value came from. No runtime traps: a slot read that isn't loaded is unreachable and panics with "not loaded".
- Per-function summary: for each parameter, the paths read (with read span and call chain); for the return value, either fixed loads with their origin, or "same as parameter i plus extra loads". Computed to a fixed point, which handles recursion.
- (judgment call) Mixing a parameter-derived value with anything else at a merge gives "nothing loaded".
- A function value chosen at runtime is assumed to read every relationship path its parameter type can reach (the doc's rule). A path stops before it revisits a model.
- (judgment call) `session.add` and `session.update` return rows with nothing loaded, and the error names that origin. (Deviation from orm.md, which says `update` keeps the loads.)
- Error format: primary span is the read in the same function, or the call that passes the value in. Labels mark "`post_item` reads `post.author`" (any file) and "these posts come from `dao.replies`" plus the query. Help: "add `.load(Post.author)` to that query". One error per pair of origin and read.

## Steps

1. **Checker.** `QueryOp::Load`, checking each argument is a relationship path (`columns.rs` gets a "path ends at a relationship" mode). `post.author` types as the target model, recorded in `typed.relation_reads`; `relation_read` in `orm/check.rs` stops reporting errors. Fail fixtures `load_column`, `load_unknown`, `load_after_select`. Files: `constructs/orm/{query,columns,check,model}.rs`, `pipeline/sema/typed.rs`, `pipeline/sema/checker/calls.rs`, `tests/fixtures/orm/fail/load_*`. Check: `just compile`, `just test-construct orm`.
2. **Runtime.** `Loaded<T>` (Clone, `PartialEq` always true, prints nothing) with `get`/`get_opt`. `Query::load(...)` adds joins (deduplicated by alias) and a load-tree entry; SELECT list extended in tree order; `Row` cursor; load tree passed to decode closures; NULL-check joined ids. Unit tests. Files: `runtime/src/{orm,orm_query,orm_query_tests}.rs`. Check: `just test-runtime orm`.
3. **Codegen.** Slot fields on model structs, per-model decoder. Lower `.load`; `all`/`first` decode through the decoder. `post.author` becomes `.get()`/`.get_opt()`. `session.add`/`update` build rows with empty slots. Pass fixtures `load_join`, `load_left_join_none`, `load_nested`, `load_two_to_same_table`, `load_with_where`, `load_self_reply`. Files: `constructs/orm/{codegen,query_codegen}.rs`, `constructs/records/codegen.rs`, `pipeline/codegen/exprs.rs`, `tests/fixtures/orm/pass/load_*`. Check: `just test-construct orm`.
4. **Load analysis inside one function.** New `constructs/orm/loads.rs`: value states, merge, walk; reports reads inside one function. Run after `checker::check` when `typed.models` isn't empty. Fail fixtures `load_missing_local`, `load_branch_intersection`, `load_from_add`, `load_lambda`. Files: `constructs/orm/{loads,mod}.rs`, `pipeline/sema/mod.rs`, `tests/fixtures/orm/fail/*`. Check: `just test-construct orm`.
5. **Across functions.** New `constructs/orm/loads_summary.rs`: fixed-point summaries, check at each call (including functions passed to `map`/`filter`), pass-through return states, runtime function-value rule, full error format. Fixtures `fail/load_across_modules/` (the doc's three-file example), `fail/load_function_value`, `fail/load_recursive`, `pass/load_across_modules/`. Check: `just test-construct orm`.
6. **Language server and editors.** Hover on `.load` (signature, JOIN or LEFT JOIN) and on `post.author`; go-to-definition from `post.author` and load paths to the model field; `.load` in method completion. Corpus entry with a nested `.load` chain; fmt case for a multi-line `.load` chain. Files: `constructs/orm/{lsp,lsp_query}.rs`, `lsp/builtins.rs`, `compiler/tests/lsp.rs`, `editors/tree-sitter-ouro/test/corpus/orm.txt`, `tests/fmt/orm_query.{in,out}.ouro`. Check: `just test-lsp`, `just test-editors`, `just test-fmt`.
7. **Docs.** `docs/orm.md` status line and "Built differs" lists; `docs/decisions.md` new "ORM relationship loading" section, replacing OURO-26 placeholders; `docs/guide.md` tested "Loading relationships" subsection after "ORM queries"; `docs/judgment-calls.md` entries for the judgment calls above; doc comment in `constructs/orm/mod.rs`. Check: `just test-guide`.

## Out of scope

- The web-forms group `load=` (doesn't exist yet).
- Collection loads (`user.posts`, `selectinload`).
- Following loads through record fields, dicts and globals (they count as nothing loaded).
- Self-joins without a relationship path (`aliased`).
- The chirp example app and `orm.session` for requests.
