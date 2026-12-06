# Compile-time checks on constants (OURO-18)

**Goal:** a checked record built from constants (a constructor or wrap whose arguments are all literals, with missing fields filled from their constant defaults) has its `check` run while compiling. A failing check is a compile error, and such a call doesn't raise.
A call with a non-literal argument still runs `check` at runtime and raises `Invalid`, as in OURO-17.

## Decisions (recorded as JC-028)

- **How the compiler runs the check:** it generates a helper program and runs it, rather than using an interpreter, which would duplicate codegen semantics (show, f-strings, overflow, regex). After analysis finds no errors, if there are constant builds, codegen emits the usual items plus a probe `main`. The probe runs each one's checked build and prints `i ok` or `i err <message>`. Cargo builds it in a separate `<build_dir>-probe` folder and the compiler runs it. The same generated code decides, so it can't disagree with runtime.
- **What counts as constant:** a `Construct`/`Wrap` where every explicit argument passes the existing `is_constant` (literal, `None`, negated number). Field defaults are already always constant, so they count. `replace` and nested constructor arguments stay at runtime.
- **A constant build doesn't raise:** it skips `call_raises`, so `h = Handle("phil")` works at top level and in `main`. A `try` around only constant builds gets the existing "`Invalid` is never raised in this `try`" error. Codegen emits the plain build at these sites.
- **The error:** it goes at the call: "`Handle("Phil!")` fails its check: <message>", with a note that `check` ran while compiling. When defaults were used, it adds "`high` uses its default `10`".
- **A probe that traps or runs longer than 10 s** is a compile error at the first site that didn't report.
- **Where it runs:** `check_project` and `compile_project` (`ouro check`, `build`, `run`). The language server doesn't run it, because it would call cargo on every edit, but it still treats constant builds as not raising.

## Steps

1. **Checker.** In `checked_build` (`compiler/src/constructs/records/checked.rs`), push a constant `Construct`/`Wrap` to a new `typed.const_checks: Vec<ConstCheck { span, record, module }>` (`pipeline/sema/typed.rs`) instead of sending it through `call_raises`. The self-construction error stays first. Rewrite `contracts/fail/checked_top_level` and `checked_unhandled` to use a non-literal argument, and add unit tests in `records/tests.rs`. Check: `just compile`, `just test-construct records`.
2. **Codegen.** `checked_value` returns `built` unchanged for spans in `const_checks`. Add `generate_probe` in `pipeline/codegen/mod.rs`, which shares setup with `generate_here`; a flag makes `program()` write a probe `main` without needing an entry `main`. Add `Gen::probes` in `records/checked.rs`: one `__probe_i()` per site, which forces the checked `Result` and reads `Invalid`'s `message`. Add a unit test on the probe text. Check: `just compile`, `just test-unit records`.
3. **Driver.** Add `compiler/src/driver/build/probe.rs`. It builds the probe with the existing `build` into `build_dir(entry)+"-probe"`, runs it with a 10 s limit, and parses each result as a pass, a failure with its message, or "didn't finish". In `compiler/src/lib.rs`, `check_project` and `compile_project` call `const_check_diagnostics` when `const_checks` isn't empty, which turns failures into errors with the notes. A build ICE stays an ICE. Check: `just compile`, `just test-unit build`.
4. **Fixtures** in `tests/fixtures/contracts/`:
   - fail: `checked_const_fails`, `checked_const_default_fails`, `checked_const_try`.
   - pass: `checked_const_passes`, `checked_runtime_args`.

   Fix any existing tests that now hit "never raised". Check: `just test-construct contracts`, `just test-construct errors`.
5. **Language server.** Update the `Checked` hover in `lsp/nav/describe.rs`. Test in `lsp/project/tests.rs` that a constant constructor isn't marked as raising and a non-literal one is. Check: `just test-lsp`.
6. **Docs.** Update the Contracts bullet in `docs/decisions.md`, the guide example and compile error in `docs/guide.md`, the status line in `docs/json.md`, the probe lowering in `docs/architecture.md`, and the `records/mod.rs` doc comment. Add `## JC-028` to `docs/judgment-calls.md`. Check: `just test-unit guide`.

## Out of scope

- Running `check` while decoding, and `implements Json` (OURO-8).
- Treating `replace`, nested constructor calls or computed expressions as constants.
- Field defaults that are themselves constructor calls.
- Compile-time check results in the language server.
- Caching probe results across runs.
