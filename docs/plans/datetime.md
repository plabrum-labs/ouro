# Plan: OURO-15, DateTime type

**Goal:** Add a built-in `DateTime`: a moment in time that always carries a UTC offset. It supports `==`, ordering, and prints as ISO 8601 text.
It is checked, generated and tested end to end, the same way `Date` is, as the type the JSON design in `docs/json.md` assumes.

## Decisions

- **What it stores:** whole seconds since 1970-01-01T00:00:00Z (`i64`), and the offset from UTC in minutes (`i16`, strictly between -24:00 and +24:00). Fixed offsets need no time-zone database; that is all `docs/json.md` asks for ("`Z` or an offset"). No IANA zone names. Whole seconds only.
- **Construction (mirrors `Date.of`):** `DateTime.of(year, month, day, hour, minute, second, offset_minutes) -> DateTime | None`. All `int`, all required, so a `DateTime` always has a zone. `None` when the local date or time doesn't exist or the offset is out of range.
- **Equality and ordering:** compare the moment only (like Python's aware datetimes), so `09:30Z == 10:30+01:00`. `Eq`, `Ord`, `Hash` hand-written on the seconds. Usable as a `sorted` key.
- **ISO text:** `print`/`str` show local time in its own offset: `2026-02-14T09:30:00Z`, `+01:00`, `-05:30`.
- **No fields.** Grammar and formatter need no change; the language server gets hover text.

## Steps

1. **Runtime:** `runtime/src/dates.rs` gets `DateTime` (`of`, shared days-since-1970 helper, `civil_from_days`, hand-written Eq/Ord/Hash). `impl Show` in `runtime/src/show.rs`; `Nullable` and `Key` in `runtime/src/lib.rs`. Unit tests in `runtime/src/tests.rs`. Check: `just test-unit dates`.
2. **Type and name:** `Type::DateTime` in `pipeline/sema/types.rs` (Display, `is_eq`, `is_printable`); `Builtin::DateTime` in `pipeline/sema/resolve/mod.rs`; map the name in `checker/types.rs`. Check: `just compile`.
3. **Checker:** `CallKind::DateTimeOf` in `typed.rs`; `DateTime.of` in `checker/calls.rs`; "is a type" errors in `checker/builtins.rs` and `checker/exprs.rs`; ordering in `constructs/operators/check.rs`; sort key in `constructs/lists/check.rs`; optional access in `constructs/records/check.rs`. Check: `just compile`.
4. **Codegen:** `pipeline/codegen/types.rs` and `pipeline/codegen/exprs.rs`. Check: `just compile`.
5. **Language server:** hover in `lsp/builtins.rs` (+ LSP test if built-ins are listed); doc comments in `constructs/dates/mod.rs` and `constructs/mod.rs`. Check: `just test-lsp`.
6. **Fixtures:** `tests/fixtures/dates/pass/datetime`, `fail/datetime_missing_offset`, `fail/datetime_compare_date`, `fail/datetime_called`. Check: `just test-construct dates`.
7. **Docs:** `docs/decisions.md` "## Dates"; `docs/guide.md` `### DateTime` section, reference entry, ordered-type lists. Check: `just test`.

## Out of scope

- `DateTime.parse` (arrives with JSON decoding, OURO-8).
- IANA zones and daylight saving.
- `now()`.
- Arithmetic, durations, Date/DateTime conversion.
- Fields (`.year`, `.hour`, ...).
- Fractional seconds.
