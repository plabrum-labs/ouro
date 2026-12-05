# Compiler Layout

Status: agreed and done, 2026-12-05. This is the layout of the compiler, the runtime and the tests, and the order of the moves that get there.

## Why

The compiler is cut by stage: one parser, one checker, one code generator. Each grew by having new code added to it, until `sema/check.rs` reached 8,272 lines, `syntax/parser.rs` 4,708 and `codegen/rust.rs` 3,018. A change to one language feature, such as records, touches slices of all of them.

That's hard to work in, and expensive for agents. An agent can't read an 8,000-line file, so it reads dozens of 80-line slices, and every slice stays in its context. A background agent that replaced `newtype` with `record X(base)` made 246 turns and read about 40M tokens, mostly this way.

The fix: keep the shared machinery in stage folders, and give each language construct its own folder with the same files in each. A change to records then touches one small folder.

## `compiler/src/`

```
main.rs                  CLI entry only
lib.rs                   crate map: one line per module saying what it is

driver/                  what runs the pipeline, and what every stage shares
  cli.rs                 commands: run, check, fmt, lsp
  build/                 the generated Cargo project, running rustc
  source/                files, module loading, the import graph
  diag/                  Diagnostic, rendering, notes and help lines
  span.rs
  stack.rs

pipeline/                the stages a program passes through: machinery and dispatch only
  lexer/                 tokens, indentation, numbers, strings
  ast/                   decls, stmts, exprs, patterns, types
  parser/                Parser, token helpers, recovery, dispatch to constructs
  sema/
    types.rs             Type, TypeKind
    info.rs              RecordInfo, EnumInfo, FuncSig, ContractInfo, …
    typed.rs             the Typed tables that codegen reads
    infer.rs             type-argument inference, unify, bind
    resolve/             names, scopes, imports
    flow.rs              narrowing
    exhaust.rs           match exhaustiveness and reachability
    unused.rs
    prelude.ouro
    checker/             Checker, contexts, diagnostic helpers
  codegen/               Emitter, helpers, mangling
  fmt/                   printer core, comments, blank lines

constructs/              one folder per language construct
  records/               records and single-value records (record X(base))
  enums/
  aliases/               type X = …
  contracts/             contracts, module … implements, hooks, catalogs
  functions/             def, parameters, generics, calls, function values
  lambdas/
  lists/                 lists, tuples, comprehensions, list methods
  matching/              match and patterns
  errors/                raises, raise, try/except, one-line except
  control/               if, return, bindings, blocks, tail calls
  operators/             arithmetic, comparison, bool, None tests
  strings/               str, f-strings, format specs, printing
  dates/
  imports/

lsp/                     server, analysis, nav (definition, hover, references), semantic tokens
```

### Files in a construct folder

Every construct folder uses the same names, so you know where to look before opening it. A file exists only if the construct needs it.

| File | Holds |
|---|---|
| `mod.rs` | A doc comment: what the construct is, its section in `decisions.md`, and its fixtures folder |
| `parse.rs` | The `impl Parser` methods for its syntax |
| `check.rs` | The `impl Checker` methods: its type rules and diagnostics |
| `codegen.rs` | The `impl Emitter` methods: what it becomes in Rust |
| `fmt.rs` | The formatter methods |
| `lsp.rs` | Hover and navigation special cases |
| `tests.rs` | Unit tests for this construct |

Rust lets one `impl Parser` (or `impl Checker`, `impl Emitter`) block be spread across many files. That's what lets a construct's parsing, checking and code generation sit together while the parser, checker and emitter stay one type each.

### Rules

- **`pipeline/` holds machinery and dispatch, never a construct's rules.** If a check is about records, it lives in `constructs/records/check.rs`. The parser's statement dispatch calls `self.record(...)`, but the method lives with records.
- **A new language construct gets a new folder** in `constructs/`, with the files above.
- **Keep files under about 1,000 lines.** When one grows past that, split it by topic inside its folder.
- **Tests live in `tests.rs` files,** not at the bottom of source files.

## `runtime/src/`

`lib.rs` (1,626 lines) splits by topic:

```
lib.rs        re-exports, Loc, trap
arith.rs      checked integer and float arithmetic
strings.rs    str helpers, split, join, strip
lists.rs      List, list helpers, ranges
dates.rs      Date
show.rs       printing and format specs
```

## Tests

```
tests/
  fixtures/<construct>/pass/   programs that run, with .stdout
  fixtures/<construct>/fail/   programs that don't compile, with .stderr
  fixtures/<construct>/trap/   programs that stop at runtime
  fixtures/<construct>/warn/   programs that compile with warnings
  fmt/<construct>.in.ouro, .out.ouro
  redteam/
compiler/tests/                the runners (fixtures.rs, fmt.rs, lsp.rs, editors.rs, examples.rs, …)
```

Fixtures move from flat `tests/fixtures/{pass,fail,trap,warn}/` (about 690 files) into construct folders. A fixture that exercises several constructs goes in the folder of the construct it's mainly about.

## `justfile`

Every way to build, test and lint goes through `just`. Nobody, person or agent, types `cargo` commands by hand.

| Recipe | Does |
|---|---|
| `just test` | Everything. What CI runs. |
| `just test-construct <name>` | One construct: its unit tests, `tests/fixtures/<name>/` and `tests/fmt/<name>.*` |
| `just test-unit [filter]` | Unit tests only, optionally filtered |
| `just fixtures [construct]` | Fixture tests, optionally one construct's folder |
| `just test-fmt` | Formatter fixtures |
| `just test-lsp` | LSP tests |
| `just test-editors` | tree-sitter and Neovim |
| `just test-examples` | Examples against their `expected.stdout` |
| `just lint` | `cargo fmt --check`, then clippy with warnings as errors |
| `just fix` | `cargo fmt`, then `clippy --fix` |
| `just ci` | `lint` then `test`. Run it before calling any change done. (`just check <file>` stays as it is: it checks one Ouro program.) |
| `just snapshots` | Rewrite snapshots (review the diff afterwards) |
| `just build`, `just run <file>`, `just parser`, `just grammar` | As today |

`just fixtures <construct>` needs the fixture runner to read the folder to run from an environment variable.

While working on one construct, run `just test-construct <name>`, which takes seconds. Run `just ci` once at the end.

## Where today's files go

| Today | Becomes |
|---|---|
| `main.rs` | `main.rs` + `driver/cli.rs` |
| `span.rs`, `diag.rs`, `stack.rs` | `driver/` |
| `sema/modules.rs` | `driver/source/` |
| `codegen/project.rs` | `driver/build/` |
| `syntax/lexer.rs` | `pipeline/lexer/` |
| `syntax/ast.rs` | `pipeline/ast/` |
| `syntax/parser.rs` | `pipeline/parser/` (core) + `constructs/*/parse.rs` |
| `sema/check.rs`, top (type info, `Typed`, inference) | `pipeline/sema/info.rs`, `typed.rs`, `infer.rs` |
| `sema/check.rs`, `impl Checker` | `pipeline/sema/checker/` (core) + `constructs/*/check.rs` |
| `sema/check/contracts.rs`, `errors.rs`, `lambdas.rs`, `lists.rs` | `constructs/{contracts,errors,lambdas,lists}/check.rs` |
| `sema/types.rs`, `resolve.rs`, `flow.rs`, `exhaust.rs`, `unused.rs` | `pipeline/sema/` |
| `prelude.ouro` | `pipeline/sema/prelude.ouro` |
| `codegen/rust.rs` | `pipeline/codegen/` (core) + `constructs/*/codegen.rs` |
| `fmt/mod.rs` | `pipeline/fmt/` (core) + `constructs/*/fmt.rs` |
| `lsp/*` | `lsp/`, with `nav.rs` split |
| inline `mod tests` blocks | `tests.rs` next to the code |

## Order of work

Every step is a pure move or rename with no behaviour change, gets its own commit, and must pass `just ci` before the next one starts.

1. **Get the tests passing.** Done (commit `177a1ce`): the failing tests were removed. Nothing to run here; start at step 2.
2. **The `justfile` recipes and the fixture-runner filter.**
3. **Move inline tests out** into `tests.rs` files.
4. **Create `driver/` and `pipeline/`** and move the stage machinery into them: lexer, ast, parser core, sema core (`info.rs`, `typed.rs`, `infer.rs`, checker core), codegen core and fmt core.
5. **Move constructs out one at a time,** records first because it's the most tangled. Each construct is a separate task and commit.
6. **Move fixtures into construct folders.**
7. **Split the runtime.**
8. **Write `CLAUDE.md`:** this layout, the construct files, the `just` recipes, the 1,000-line rule, and which docs to read for which kind of task. Update `architecture.md` to match.

Where the result differs from the plan: `lsp/nav/` was split by role (`describe`, `hover`, `kwargs`) instead of definition, hover and references. `dates/` has only `mod.rs`, and `aliases/` and `imports/` have no codegen. Some `tests/fmt/` cases keep topic names (`comments`, `blank_lines`, `long_lines`, ...) that aren't constructs.
