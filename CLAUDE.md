# Ouro

A toy language with Python-like syntax. The compiler is in Rust and generates Rust.

## Layout

- `compiler/src/main.rs`: CLI entry only. `lib.rs`: crate map.
- `compiler/src/driver/`: runs the pipeline and holds what every stage shares: `cli.rs`, `build/` (generated Cargo project, rustc), `source/` (files, module graph, `source/library/` embedded Ouro library modules), `diag/`, `span.rs`, `stack.rs`.
- `compiler/src/pipeline/`: the stages, machinery and dispatch only: `lexer/`, `ast/`, `parser/`, `sema/` (types, info, typed, infer, resolve, checker, flow, exhaust, unused, `prelude.ouro`), `codegen/`, `fmt/`.
- `compiler/src/constructs/<name>/`: one folder per language construct: aliases, contracts, control, dates, enums, errors, functions, imports, lambdas, lists, matching, operators, records, strings.
- `compiler/src/lsp/`: language server (`analysis`, `builtins`, `project`, `rpc`, `nav/{describe,hover,kwargs}`).
- `compiler/tests/`: runners (`fixtures.rs`, `fmt.rs`, `lsp.rs`, `editors.rs`, `examples.rs`, `guide.rs`, `cli.rs`, ...).
- `runtime/src/`: the crate linked into every program: `arith`, `strings`, `lists`, `dates`, `show`, `lib.rs`.
- `tests/fixtures/<construct>/{pass,fail,trap,warn}/`: pass has `.stdout`, fail has `.stderr`, trap stops at runtime, warn compiles with warnings. A fixture that covers several constructs goes with the one it is mainly about.
- `tests/fmt/`: formatter cases, `NAME.in.ouro` and `NAME.out.ouro`. Most are named after a construct; a few are topics (`comments`, `blank_lines`, `long_lines`).
- `editors/`: tree-sitter grammar and Neovim setup. `examples/`: sample programs.

## A construct folder

Files exist only if the construct needs them:

| File | Holds |
|---|---|
| `mod.rs` | doc comment: what it is, its section in `decisions.md`, its fixtures folder |
| `parse.rs` | `impl Parser` methods for its syntax |
| `check.rs` | `impl Checker` methods: type rules and diagnostics |
| `codegen.rs` | `impl Gen` methods: what it becomes in Rust |
| `fmt.rs` | `impl Formatter` methods |
| `lsp.rs` | hover and navigation special cases |
| `tests.rs` | unit tests |

Rules:

- New construct code goes in its folder, not in `pipeline/`: a check about records goes in `constructs/records/check.rs`.
- Older code that mixes several constructs is still in `pipeline/` (all of dates, for example). If a construct's folder doesn't have what you're looking for, grep `pipeline/`.
- A new construct gets a new folder in `constructs/`.
- Keep files under about 1,000 lines. Split by topic inside the folder.
- Tests live in `tests.rs` files, not at the bottom of source files.
- A language feature is done only when the parser, checker, codegen, formatter, tree-sitter grammar and language server all handle it.

## Comments

Write as few as possible. Names and types should carry the meaning.

- Default to no comment. Add one only for something the code can't say: a non-obvious invariant, a workaround, a surprising choice.
- No doc comments that restate the name or signature (`/// The quote keyword.` on `quote_kw`).
- One line where possible. Design rationale goes in `docs/decisions.md` or `docs/architecture.md`, not in code.
- No history, ticket refs or "step N" notes. That's what git is for.
- Don't add comments to code you aren't otherwise changing. When you change code, fix or delete comments it made stale.
- The `mod.rs` doc comment of a construct folder stays, kept to a few lines.

## Commands

Use `just` recipes, not raw cargo commands. If no recipe fits, add one to the `justfile`.

- `just compile`: compile the compiler and its tests without running anything. The fastest check while editing.
- `just test-construct <name>`: unit tests, `tests/fixtures/<name>/` and `tests/fmt/<name>.*`. Use this while working.
- `just ci`: `lint` then `test`. Run it once before calling a change done.
- `just test`, `just lint`, `just fix` (fmt and clippy --fix).
- `just test-unit [filter]`, `just fixtures [construct]`, `just test-fmt`, `just test-lsp`, `just test-editors`, `just test-examples`.
- `just snapshots`: rewrite snapshots. Review the diff afterwards.
- `just run <file>`, `just check <file>`, `just build`, `just parser`, `just grammar`.

## Which doc to read

| Task | Read |
|---|---|
| Language design question, what was decided | `docs/decisions.md`, then `docs/design.md` |
| Why Ouro is the way it is | `docs/philosophy.md` |
| How the language behaves (tested examples) | `docs/guide.md` |
| How the compiler works, how a feature lowers to Rust | `docs/architecture.md` |
| Where code goes, file layout rules | `docs/layout.md` |
| What a milestone delivers | `docs/v0.md`, `docs/v1.md` |
| Open calls made without review | `docs/judgment-calls.md` |
| History of the overnight build | `docs/build-log.md` |
| Web demo sketches (nothing built) | `docs/web-forms.md`, `docs/json.md`, `docs/orm.md`, `docs/serve.md`, `docs/ui.md` |

Read the section you need, not the whole file.
