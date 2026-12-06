# Listing over a Query[T] (OURO-29)

**Goal:** A listing body may return `Query[M]` or `q.map(f)` (`M` a model). The handler gets `total` from a SQL count, adds `ORDER BY` (request `sorts`, declared `sort=`, the query's own `order_by`, then `M.id`) and `LIMIT/OFFSET`, runs the query and maps `f` over the rows. `sort=` is checked at compile time against `M`. The runtime gets `Query::listing_order`, `Query::page` and `Query::total`. In-memory `list[T]` listings keep working as now.

## Decisions (recorded in docs/judgment-calls.md as JC-039)

- `q.map(f)` (lambda or named function, `fn(T) -> U`, no `raises`) returns a hidden `orm.MappedQuery[T, U]` with no methods: the listing needs `T` to check `sort=` and decode rows.
- A listing's `return` accepts `list[I]`, `Query[I]` or `MappedQuery[M, I]` against `-> list[I]`. Mixing list and query returns, or two models, is an error.
- A query listing needs a model row type; a query after `select` is an error.
- `sort=` on a listing that returns a plain list is an error.
- `sort=` is a list literal of columns of `M` (own or through relationships, adding joins), optionally `.desc`. A relationship field is not a column; a column listed twice is an error. Every storable scalar column is orderable.
- Order: request `sorts`, declared `sort=`, the query's own `order_by`, then `M.id`, no dedupe.
- Listing terms use `ASC/DESC NULLS LAST`; plain `.order_by` is unchanged.
- The listing's limit/offset replace the query's. `total` is `COUNT(*)` with no order, limit or offset.
- Request `sorts`: `[{"column", "direction"?}]`, direction `"asc"` (default) or `"desc"`. Column must be in `sort=`. Names follow `Router.names` per path segment (`author.handle`). Problems go into the 422, which lists allowed columns.
- A `sorts` key on a plain-list listing stays an unknown-field 422.
- Internal: runtime `orm::Mapped<T, F: ?Sized>{query, f: Func<F>}` with manual Clone/PartialEq/Debug/Show; `types.rs` maps `MappedQuery` to it. `Typed` gains `listing_sources: HashMap<FuncId, ListingSource{model, item, mapped}>` and `listing_sorts`. Parser, formatter and tree-sitter need no change: `sort=` is already a keyword setting and `.map` an ordinary method call.

## Steps

1. **Runtime API.** `runtime/src/orm_query.rs`: `Frag::order_term(frag, desc)` (ASC/DESC NULLS LAST), `Query::listing_order(first)`, `Query::page(limit, offset)`, `try_total`/`total`, `Mapped<T, F>`. `runtime/src/web.rs`: `decode_sorts(value, allowed, camel, p) -> Option<Vec<(usize, bool)>>`. Tests in `orm_query_tests.rs`, `tests.rs`. Check: `just test-runtime`.
2. **`.map` on queries.** `record MappedQuery[T, U]` in embedded `orm.ouro`; `QueryOp::Map` in `orm/query.rs`; methods on it are errors. Extend `is_orm_hidden` (`columns.rs`), `.map` lowering (`query_codegen.rs`), type mapping (`pipeline/codegen/types.rs`), loads walker (`loads.rs`, like `ListMethod::Map`). Fixtures `orm/fail/query_map_method`, `query_map_not_function`, `query_map_raises`. Check: `just test-construct orm`.
3. **Listing returns.** Hook `return_stmt` (`control/check.rs`) into new `constructs/web/listing.rs`: accept three return shapes, fill `listing_sources`. Errors: mixed returns, query after `select`, map item not the list item. Fixtures `web/fail/listing_mixed_returns`, `listing_selected_query`, `listing_map_wrong_item`. Check: `just test-construct web`.
4. **`sort=` check** in `web/listing.rs`. Allow column refs in this setting (`orm/columns.rs` context flag), check against `M`, store `listing_sorts`. Replace the "Columns come with the ORM" arm in `web/forms.rs`. Fixtures `web/fail/sort_unknown_column`, `sort_wrong_model`, `sort_relation_field`, `sort_duplicate`, `sort_on_list`, `sort_not_list`. Check: `just test-construct web`.
5. **Codegen.** `web_inputs` decodes `sorts` for query listings via `decode_sorts`. Query branch of `web_listing` in new `web/listing_codegen.rs`: joins for sort columns, `total`, request and declared terms, `listing_order`, `page`, `all(decode M)`, map. Fixtures `web/pass/listing_query` (default order with id ties, request desc, nulls last, relationship column, pages with total/has_more, DAO order_by and limit overridden, 422s for bad column/direction), `web/pass/listing_query_unmapped`, `web/fail/not_loaded_listing_map`. Check: `just test-construct web`.
6. **Language server.** `web/lsp.rs`: hover on `sort` describes the default order and sortable columns. `orm/lsp_query.rs`: hover/definition on columns inside `sort=`, hover on `.map` and `MappedQuery`. Tests in `compiler/tests/lsp.rs`. Check: `just test-lsp`.
7. **Docs.** JC-039 in `docs/judgment-calls.md`; `docs/decisions.md` (Web forms listing, ORM `.map`); `docs/web-forms.md` status and checks; `docs/orm.md` `.map` row and status; `docs/guide.md` tested section "Listings over a query"; doc comments in `constructs/web/mod.rs`, `constructs/orm/mod.rs`. Check: `just test-guide`.

## Out of scope

- `filters=` and request filtering (OURO-31); `search=` (OURO-30); sorting by filter columns.
- A runtime WHERE API; `load=` beyond an id; cursor paging; `MappedQuery` outside listings.
