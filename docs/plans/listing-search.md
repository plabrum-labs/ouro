# Listing search= columns (OURO-30)

**Goal:** A query listing may declare `search=[M.col, M.rel.col]` (string columns, own or through relationships, which add joins). A request's `search` adds a case-insensitive WHERE across those columns, rows matching more columns come first, and `total` counts only the matches. A `search` sent to a listing with no `search=` columns is a 422. The runtime gets `Query::search`, which adds the WHERE and returns the rank term. The existing `where_`/`join` are reused.

## Decisions (recorded in docs/judgment-calls.md as JC-040)

- `search=` is a list literal of columns of `M`, checked the way `sort=` is: same model, a relationship field is not a column, no duplicates. Each column must be `str` or `str | None`. Any other type is an error, and so is `.desc`. `search=[]` is allowed and means there are no search columns.
- `search=` on a listing that returns a plain list is an error, as `sort=` is.
- Matching is `instr(lower(col), lower(?)) > 0`, with the text bound as a parameter. No LIKE, so `%` and `_` match literally. `lower()` is SQLite's, so case folding is ASCII-only (documented). A NULL column doesn't match.
- A row matches when any column matches. Its rank is the sum of `COALESCE(hit, 0)` over the columns.
- Order: rank DESC first (only when a search is given), then the request's `sorts`, the declared `sort=`, the query's `order_by`, then `M.id`. That is the "best match first" rule in web-forms.md.
- The request key is `search`. Its value is a string or `null`. It is trimmed. `null` or an empty string after trimming means no search. Any other JSON type is a 422.
- `search` is a known key on every listing. A non-null `search` on a listing with no `search=` columns (any plain-list listing, or a query listing without `search=`) is a 422: "this listing has no search columns", even when the text is empty.
- Internal: `Typed` gains `listing_searches: HashMap<FuncId, Vec<ColumnRef>>`. `listing_sort` and the search check share one column-list helper.
- The parser, formatter and tree-sitter grammar need no change. `search=` already parses, formats and highlights as a keyword setting, like `sort=`.

## Steps

1. **Runtime.** `runtime/src/orm_query.rs`: `Frag::search_hit(col, text)` (COALESCE'd `instr(lower(..), lower(?)) > 0`); `Query::search(self, cols: &[Frag], text: &str) -> (Query<T>, Frag)` that `where_`s the OR of the hits and returns the rank term (hits summed, `order_term(.., true)`). `runtime/src/web.rs`: `decode_search(value, p) -> Option<String>`. Tests in `orm_query_tests.rs`, `tests.rs`: rank order, NULL columns, `%`/`_` literal, parameter order with joins, `total` under search. Check: `just test-runtime`.
2. **Checker.** `constructs/web/listing.rs`: factor `listing_sort` into `listing_columns(id, decl, "sort" | "search")`; add `listing_search` (rejects `.desc` and non-string columns), store in `listing_searches` (`pipeline/sema/typed.rs`). Call it after `listing_sort` in `constructs/functions/check.rs`. In `web/forms.rs`, split `"search"` out of the not-built arm. Fixtures `web/fail/search_not_str`, `search_desc`, `search_on_list`, `search_not_list`, `search_duplicate`, `search_relation_field`, `search_wrong_model`, `search_unknown_column`. Check: `just test-construct web`.
3. **Codegen.** `web/codegen.rs` `web_inputs`: `"search"` known for listings, decoded with `decode_search` into `__search`, no-columns 422. `web/listing_codegen.rs` `web_listing_query`: joins over `sort=` and `search=` columns together, search frags, `__q.search(..)` before `total`, rank term first. `web_search_names` helper. Fixture `web/pass/listing_search` (mixed case, two-column rank, relationship column, total/has_more, empty/null ignored, with request sorts, literal `%`, non-string 422). Extend `web/pass/listings` and `web/pass/listing_query` with the no-columns 422. Check: `just test-construct web`.
4. **Language server.** `web/lsp.rs`: `search_hover` (columns, matching rule, rank-first order, request key); `filters` keeps old text. Columns in `search=` get hover/definition via `typed.columns` (`orm/lsp_query.rs`). Test `listing_search_hover_and_definition` in `compiler/tests/lsp.rs`. Check: `just test-lsp`.
5. **Docs.** JC-040 in `docs/judgment-calls.md`; `docs/decisions.md` Web forms search bullet; `docs/web-forms.md` status and search bullet; `docs/orm.md` status if needed; `docs/guide.md` tested subsection "Searching a listing" under "Listings over a query"; doc comments in `constructs/web/mod.rs`, `listing_codegen.rs`. Check: `just test-guide`.

## Out of scope

- `filters=` and request filters (OURO-31).
- Semantic or full-text (FTS5) search, and Unicode case folding.
- Weighting columns differently, and search on `MappedQuery` outside listings.
