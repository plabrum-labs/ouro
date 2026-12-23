# Ouro

A statically typed, functional language with Python's syntax. The compiler is Rust and generates Rust, which it builds into a native binary. To see the language, read the `writing-ouro` skill and the shipped libraries in `library/`.

## Principles

In order of priority when they conflict:

1. **If it compiles, it doesn't crash.** An operation that can fail says so in its type (`T | None`, `raises`) or the program is rejected. The only runtime traps: integer overflow, division by zero, stack exhaustion, out of memory.
2. **The compiler carries the complexity.** Errors are Python `raise`/`try`/`except`, checked and lowered to results; the user never writes `Ok`/`Err`. Types of locals and lambda parameters are inferred; tail calls become loops.
3. **Readable to anyone who knows Python.** Python syntax wherever the meaning is the same. Departures: no truthiness, no negative indexing, `fn(x) => e` lambdas. When a Python habit doesn't work, the error says what to write instead.
4. **Values don't change.** No mutation, no reassignment, no shadowing. Iteration is recursion, comprehensions and list methods. `replace(r, f=v)` copies.
5. **Model the data exactly.** `record X(base)` makes a distinct type; optional is `T | None` and must be checked; `Eq` is opt-in (`implements Eq`); `float` is not `Eq`.
6. **Explicit where it matters.** Explicit `return`; unused results discarded with `_ = f()`; explicit conversions; importing never registers anything.
7. **Rust is invisible.** Diagnostics and traps point at Ouro source. Only shipped libraries may use the escape hatch (`rust.T`, `extern def`).
8. **A small compiler; the rest is Ouro.** A feature goes in an Ouro library unless it can't be written in Ouro. The syntax is fixed: a new feature is a function, a contract or a macro use (`word name(...) -> T: block`), not new grammar. Declaration keywords are macros.

Design decisions are Claude's to make, in planning, tickets and implementation: pick the option that best fits these principles, record why in a tt comment, and keep going. Ask only when no option fits them or the change is expensive to undo (removing user-facing features, changing the syntax).

Finish what you start; never end with a list of follow-ups. A bug you find on the way, fix in the same piece of work, with its test. Only if it can't be fixed there, file one tt ticket and don't repeat it in your report. Don't report observations that need no action (a file still under its size limit).

## Layout

- `crates/compiler/src/`: the compiler. Read `crates/compiler/src/CLAUDE.md` before changing it.
- `library/`: the shipped Ouro modules (`core`, `orm`, `web`, `json`, `macros`, ...), embedded in the compiler.
- `runtime/`: `ouro_rt`, the crate linked into every program (arithmetic, strings, lists, dates, show, JSON, regex, database handles, SQLite and HTTP glue).
- `syntax/`: `ouro_syntax`, the syntax tree, its schema (`schema.rs`: views, builders, `validate`) and the macro protocol (`macros.rs`). Linked into the compiler, the built-in macros and programs with macro code, never an ordinary program.
- `builtins/`: the shipped macros compiled to Rust (`generated.rs`, written by `just builtins`).
- `examples/`: `notes_api` and `chirp`, web apps on `web`, `orm` and `deps`. `just test` in an example's folder compares its output with `expected.stdout`; run it after changing those libraries.
- `editors/tree-sitter-ouro/`: the grammar. After editing `grammar.js`, run `just grammar` and commit the generated `src/`. `editors/nvim/`: Neovim setup, not tested.

## Commands

Use `just` recipes, not raw cargo. If no recipe fits, add one.

- `just compile`: build everything, run nothing. The fastest check.
- `just test [filter]`: unit tests. About 2 seconds; run it constantly.
- `just ci`: lint (rustfmt on uncommitted changes, clippy) and unit tests. About 2 seconds. Run before committing.
- `just fix`, `just snapshots` (rewrite the formatter cases, then review the diff), `just builtins` (after editing shipped macros; run twice), `just grammar`, `just run <file>`, `just check <file>`.

## Tests

The compiler has one kind of test: unit tests. They never build or run an Ouro program.

- They live in the `tests.rs` of the folder whose code they test.
- They run in process: call the lexer, parser, checker, formatter, language server or runtime functions directly. No subprocesses, no rustc, no network, no sleeps. Read files only from test data checked in beside the test.
- The input is an inline source string, as small as shows the rule.
- Assert the exact thing the rule decides: the diagnostic message, the type, the formatted text, the value. "Doesn't panic" and "output isn't empty" are not assertions.
- One test per rule. Before keeping a test, break the code it covers and watch it fail.
- Each test runs in well under 100 ms. `just test` stays around 2 seconds; if it doesn't, something is wrong.

`library_modules_check_cleanly` type-checks every shipped module. After a codegen or runtime change, `just run` a small program in the scratchpad that uses it; don't commit it.

**Never write:**

- sweeps: every prefix, every cut point, every file through every tool;
- budgets or thresholds (allowed diagnostic counts, timings);
- tests of docs, tests that a list or registry is complete, or tests of test helpers;
- tests that start an editor;
- snapshot tests, except `crates/compiler/src/pipeline/fmt/cases/`;
- compiler tests that build or run Ouro programs;
- a second test of a rule that already has one.

When you change a feature, delete tests that no longer pin down a rule. A few good tests beat many weak ones, and deleting a weak test is an improvement.

## Code

- Keep files under about 1,000 lines; split by topic inside the folder.
- A language feature is done when the parser, checker, codegen, formatter, tree-sitter grammar and language server all handle it.
- Comments: as few as possible; names and types carry the meaning. Write one only for what the code can't say (a non-obvious invariant, a workaround). One line. No doc comments that restate the name, no history, no ticket refs. Don't add comments to code you aren't changing; delete comments your change makes stale.
- No docs folder. What a future session needs goes in the nearest `CLAUDE.md`, kept short. Rationale for a change goes in its commit message.
