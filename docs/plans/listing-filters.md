# Listing filters= (OURO-31)

**Goal:** A listing that returns a query can declare `filters=[M.col, M.rel.col]`. The compiler checks the column types and request names, and stores a filter kind for each column. A request's `filters` are decoded and added to the SQL as `WHERE` conditions joined by AND, before search, `total` and paging. Every problem goes into the one 422, and each message says what would have been accepted.

## Decisions (recorded in docs/judgment-calls.md)

- `filters=` is checked like `sort=`: a list literal of columns of the listing's model; a relationship field, `.desc`, or `filters=` on a listing returning a plain list is an error. `filters=[]` means no filter columns.
- Column type decides the kind: `str` → text and enum, `int`/`float` → range, `Date` → date, `DateTime` → date by whole UTC days (compared with `julianday()`), `bool` → boolean, payload-free enum → enum, `T | None` adds null.
- An id column is one whose type is some model's id type (`Post.id`, `Post.author_id`, `Post.reply_to`). Values are JSON ints or strings, following the id's base type. Other newtypes, lists, records and payload enums have no filters; the message lists the supported types.
- The request name is the dotted path (`author.handle`). Two columns clash if equal in snake case or camelCase. The error points at the second and labels the first.
- Wire shapes: text `{operation, value}` (`contains`/`starts_with`/`ends_with` lower both sides; `equals` exact), enum `{values}` (empty matches nothing), range and date `{start?, finish?}` (inclusive, null = open; `start > finish` is a problem), boolean `{value}`, null `{is_null}`. Keys follow the listing's naming. Unknown keys are problems.
- Enum values are case names as stored. A wrong value is reported with the cases. An int range rejects non-integers.
- Filters are ANDed; a column may appear twice. A non-null `filters` on a listing with no filter columns is a 422.
- A request may also sort by orderable filter columns (str, int, float, Date, DateTime, ids, optionally `| None`).
- Internal: `Typed.listing_filters: HashMap<FuncId, Vec<(ColumnRef, FilterSpec)>>`; checker code in `constructs/web/listing_filters.rs`. No parser/fmt/tree-sitter change: `filters=` already parses as a setting.

## Steps

1. **Runtime.** `runtime/src/web.rs`: `FilterCol`, `FilterKind`, `decode_filters` (keeps going after bad items, reports everything). `runtime/src/orm_query.rs`: `Frag::filter`. Tests in `orm_query_tests.rs` and `runtime/src/tests.rs`. Check: `just test-runtime filter`.
2. **Checker.** `constructs/web/listing_filters.rs`: reuse `listing_columns`, classify types into `FilterSpec`, check duplicate names, store in `Typed.listing_filters`. Call after `listing_search` in `constructs/functions/check.rs`; register in `web/mod.rs`; drop "not built" in `web/forms.rs`. Check: `just compile`.
3. **Fail fixtures** in `tests/fixtures/web/fail/`: `filters_unsupported_type`, `filters_duplicate`, `filters_camel_clash`, `filters_desc`, `filters_on_list`, `filters_not_list`, `filters_relation_field`, `filters_wrong_model`, `filters_unknown_column`. Check: `just test-construct web`.
4. **Codegen.** `web/codegen.rs` `web_inputs` decodes `filters`; `web/listing_codegen.rs` emits the `FilterCol` table, adds orderable filter columns to sort names, joins for filter columns, and `where_` filters before search and total. Check: `just compile`.
5. **Pass fixtures.** `web/pass/listing_filters` covering each filter type, null, enum, ids, relationship column, DateTime days, total/has_more, filters with search and sort, sort by a filter column, a multi-problem 422. Extend `listings` / `listing_query` with the no-filter-columns 422. Check: `just test-construct web`.
6. **Language server.** `web/lsp.rs` `filters_hover`; hover and go-to-definition on columns in `filters=`; test `listing_filters_hover_and_definition` in `compiler/tests/lsp.rs`. Check: `just test-lsp`.
7. **Docs.** `docs/web-forms.md` (built), `docs/decisions.md` filters bullet, `docs/guide.md` "Filtering a listing" after "Searching a listing", judgment-calls entry, doc comments. Check: `just test-guide`.

## Out of scope

- Distinct-value endpoints for filter dropdowns.
- OR or negated filter groups; filters on queries outside listings.
- Unicode case folding for text filters.
- Filters on JSON or list columns, and on newtypes that aren't model ids.
