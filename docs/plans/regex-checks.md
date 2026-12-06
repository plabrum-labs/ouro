# OURO-16: regex and the checks library

**Goal:** add a whole-string regex engine to the runtime, an `Ord` bound for generic functions, and a shipped `checks` library module with `Invalid`, `length`, `matches`, `between` and `max_items`. Fixtures, the language server and docs are covered too.

Owner's decisions (ticket comment): `T: Ord` bound for generic functions (int, float, str, Date, DateTime; `< <= > >=`, f-strings, `str()`, not `==`); `record Invalid:` with `message: str`; `matches` reaches the engine through an internal module only shipped library files can import; hand-written engine in `runtime/src/regex.rs` (literals, `.`, `[...]`, `[^...]` with ranges, `\d \w \s`, escaped punctuation, `* + ?`, groups, `|`; no `{m,n}`, lazy quantifiers, backreferences); always whole-string, `^` and `$` invalid; an invalid pattern stops the program at runtime.

## Decisions (internal details)

- D1: `min` and `max` are built-ins and can't be parameter names, so: `length(s: str, min_len: int, max_len: int)`, `between[T: Ord](x: T, low: T, high: T)`, `matches(s: str, pattern: str)`, `max_items[T](xs: list[T], n: int)`, each `-> None raises Invalid`. Messages: `must be {min_len} to {max_len} characters`, `must match {pattern}`, `must be between {low} and {high}`, `must have at most {n} items`. Length counts code points, like `len`.
- D2: the internal module is `ouro_regex`, with one built-in `full_match(s: str, pattern: str) -> bool` (`Builtin::FullMatch`), not in `Builtin::ALL`. Only files loaded from the embedded library can import it (a `library: bool` flag on `ParsedFile` and `ModuleInfo`). A user import gets the usual `no module named` error; a project file named `ouro_regex` never hijacks a library import.
- D3: the engine parses into a small tree and simulates all paths at once (no backtracking, no exponential time). Recompiled every call. Invalid pattern: `runtime error: invalid pattern "<p>": <reason>`, located at the call inside `<ouro>/checks.ouro`.
- D4: in the body, `T: Ord` allows `< <= > >=` between two values of the same `T`, and `print`, `str()` and f-strings on `T` and `T | None`. `==` stays rejected unless `T` is also `Eq`. Rust bound: `Clone + PartialOrd + ::ouro_rt::Show + 'static + ::ouro_rt::Nullable`.
- D5: the bound error becomes "the only bounds that exist are `Eq` and `Ord`". `Ord` on a record or enum type parameter is rejected like `Eq`.

## Steps

1. **Regex engine.** `runtime/src/regex.rs` with parser, matcher and `pub fn full_match(s: &Str, pattern: &Str, loc: &Loc) -> bool` trapping through `trap()`; `mod regex` and export in `runtime/src/lib.rs`; `mod regex_tests` in `runtime/src/tests.rs`. Tests for every feature and every invalid form (`^ $ { } *?`, lone `\`, unbalanced `(`/`[`, bad range, nothing-to-repeat). Check: `just test-runtime regex`.
2. **`Ord` bound in checker and codegen.** `sema/info.rs` `TypeParamInfo.ord`; `typed.rs` `param_ord`, `is_ord`; `checker/decls.rs` bound parsing; `constructs/operators/check.rs` comparisons; printable check accepting `Ord` params in `checker/builtins.rs` and `checker/exprs.rs`; call-site check in `constructs/functions/check.rs` (wrapped record: "pass `.value`"; record/enum/tuple: "only int, float, str, Date and DateTime are `Ord`"); `codegen/types.rs`; `lsp/nav/hover.rs`. Unit tests in `constructs/functions/tests.rs`; refresh bound-error snapshots. Check: `just test-construct functions`, `just fixtures contracts`.
3. **`Ord` fixtures** in `tests/fixtures/contracts/`: pass `generic_ord`; fail `generic_ord_record`, `generic_ord_wrapped`, `generic_ord_enum_tuple`, `generic_ord_eq_rejected`, `generic_ord_bad_bound`. Check: `just fixtures contracts`.
4. **Internal `ouro_regex` module.** `resolve/mod.rs`, `resolve/imports.rs` (library only), `library` flag in `driver/source/mod.rs` and `compiler/src/lib.rs`, `checker/builtins.rs` signature, `codegen/exprs.rs` emitting `::ouro_rt::full_match(..., loc)`, `lsp/builtins.rs` hover; adjust `driver/source/tests.rs`; unit tests in `constructs/imports/tests.rs`. Check: `just test-construct imports`.
5. **`checks` module.** `compiler/src/driver/source/library/checks.ouro` and its entry in `library.rs`. Check: `just test-unit library`, `just test-construct imports`.
6. **`checks` fixtures** in `tests/fixtures/imports/`: pass `library_checks`, `library_checks_shadowed/`; fail `library_checks_internal_import`, `library_checks_between_record`, `library_checks_unhandled`; trap `library_checks_bad_pattern`. Check: `just fixtures imports`.
7. **Language server.** Hover on `between`, `Invalid`, `e.message`; go-to-definition into `checks.ouro`; no diagnostics for it. `lsp/project/tests.rs`, `compiler/tests/lsp.rs`. Check: `just test-lsp`.
8. **Docs.** `json.md`, `decisions.md`, `guide.md` (tested Checks subsection and a `T: Ord` example), `architecture.md`, `judgment-calls.md` (Q1–Q3, regex scope, D1–D5). Check: `just ci`.

## Out of scope

- The `Checked` contract and running checks during JSON decoding.
- `implements Ord` on records and enums; `Ord` on lists or tuples; `Hash`.
- Regex `{m,n}`, lazy quantifiers, backreferences, anchors, search, captures; a public regex module; caching patterns.
- Reporting a regex trap at the user's call site.
- LSP completion (doesn't exist); tree-sitter or formatter changes (bound syntax already parses).
