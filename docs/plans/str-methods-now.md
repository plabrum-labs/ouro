# OURO-21: str methods and now()

**Goal:** Give `str` its first four methods: `s.contains(x)`, `s.startswith(x)`, `s.endswith(x)` and `s.lower()`. Add a built-in `now() -> DateTime` that returns the current time with offset 0, so it prints with `Z`. Both go through the checker, codegen, the language server, tree-sitter, fixtures and docs.

## What already exists
- Method calls already parse, format and highlight, so the grammar and the formatter need no change.
- List methods are handled by `list_method` in `constructs/lists/check.rs`. It is called from the `Type::List` arm in `pipeline/sema/checker/calls.rs` and records `CallKind::ListMethod`, which `pipeline/codegen/exprs.rs` lowers. Any other built-in type hits the `_` arm, which reports "has no method" with a note from `builtin_method_note` in `checker/mod.rs`.
- Free built-ins (the `strip` pattern) are spread over several files: the `Builtin` enum, `ALL` and `name()` in `resolve/mod.rs`, the signature in `checker/builtins.rs`, lowering in `codegen/exprs.rs`, and hover text in `lsp/builtins.rs`. Two tests require every entry in `Builtin::ALL` to have hover text and a `### \`name\`` heading in the guide.
- `DateTime` in `runtime/src/dates.rs` is `{secs: i64, offset: i16}`.

## Internal decisions
- Add `CallKind::StrMethod(StrMethod)`, with `enum StrMethod { Contains, StartsWith, EndsWith, Lower }`, in `sema/typed.rs`. Checking goes in `constructs/strings/check.rs` and lowering in `constructs/strings/codegen.rs`.
- The runtime gets `str_contains`, `str_startswith`, `str_endswith`, `str_lower` and `DateTime::now()`. The receiver is evaluated before the argument.
- `now` is added as `Builtin::Now`.

## Design calls (recorded in docs/judgment-calls.md)
1. Built-in types now get methods, starting with these four on `str`.
2. The names follow Python (`startswith`, `endswith`, `lower`), and `contains` is a method. `in` stays list-only.
3. `"a" in s` stays an error, but its note now points to `s.contains(x)`.
4. Each method takes exactly one positional `str` argument (`lower` takes none). There are no keywords, no tuple of prefixes and no start/end.
5. `lower` uses full Unicode lowercasing.
6. An empty argument gives `True`, as in Python.
7. `split`, `strip`, `join` and `chars` stay free functions. The "no method" note lists the four `str` methods.
8. `now()` returns UTC only and takes no arguments.

## Steps
1. **Runtime.** Add the four string functions to `runtime/src/strings.rs` and `DateTime::now()` to `runtime/src/dates.rs`, with unit tests.
2. **`now` as a built-in.** Add it to `resolve/mod.rs` and check it in `checker/builtins.rs`: no parameters, returns `DateTime`. Lower it in `codegen/exprs.rs`.
3. **Checking `str` methods.** Add `StrMethod` to `typed.rs` and `str_method` to `constructs/strings/check.rs`. Add a `Str` arm and an `Optional(Str)` arm in `calls.rs`. Update `builtin_method_note`, and change the `in` note in `constructs/operators/check.rs`.
4. **Lowering `str` methods.** Add `str_method` to `constructs/strings/codegen.rs` and dispatch to it from `codegen/exprs.rs`.
5. **Language server.** Hover text for `Now` and for each `str` method. A new `constructs/strings/lsp.rs` with a `call_hover`, hooked into `lsp/nav/describe.rs`. Hover tests in `compiler/tests/lsp.rs`.
6. **Tree-sitter.** Add `now` to the builtins in `highlights.scm`, and a corpus case for `str` method calls.
7. **Fixtures.** Add `strings/pass/str_methods`, `strings/fail/str_method_errors`, `dates/pass/now` and `dates/fail/now_args`, and regenerate the affected `.stderr` files.
8. **Docs.** Update `docs/decisions.md` and `docs/guide.md`, and add JC-032 to `docs/judgment-calls.md`.

## Out of scope
- Other `str` methods, and methods on `int`, `float`, `Date` or `DateTime`.
- `in` as a substring test.
- Time zones, local time, fractional seconds, and `DateTime` fields and arithmetic.
- Using a method as a value without calling it (`s.lower` with no parentheses).
- The rest of OURO-10.
