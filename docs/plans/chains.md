# Method chains across lines (OURO-22)

**Goal.** When a chain of two or more `.method(...)` calls inside brackets is too long, the formatter breaks it before each `.method`, one per line. The formatter never adds parentheses (same rule as binary operators).
Prove the lexer, parser and tree-sitter accept a leading `.` inside brackets, and add `tests/fmt/chains.*`.

## Findings

- The lexer and parser already accept a leading `.` inside brackets (`pipeline/lexer/indent.rs` `newline` / `bracket_continues`).
- Tree-sitter should too: newlines are `extras`, and `scanner.c` emits NEWLINE/INDENT/DEDENT only when asked, never inside brackets.
- Today a chain is nested `Call{Field}` nodes (`pipeline/fmt/mod.rs` `expr_kind`) and only breaks inside argument lists.

## Decisions (judgment calls, recorded as JC-033)

1. Only chains with **two or more** method calls get this. `obj.method(long args)` keeps breaking its arguments.
2. Applies at any bracket depth, never at depth 0. No parentheses are added.
3. The head (everything before the first method call, e.g. `self.students` or `f(x)`) stays on the first line. Each `.name(args)` goes on its own line at the **same indent as the head**, like broken binary operators. Field accesses and `[i]` after a call stay on that call's line. The chain is one group: if it breaks, every link breaks; each argument list still fits or breaks on its own.
4. Code goes in `constructs/functions/fmt.rs` (`pipeline/fmt/mod.rs` is at 899 lines).

## Steps

1. **Parser unit test.** `(xs\n    .filter(f)\n    .map(g))` parses to the same AST as the one-line form. Files: `compiler/src/pipeline/lexer/tests.rs` (or the parser tests). Check: `just compile`, `just test-unit`.
2. **Soft break helper.** A sibling of `break_before` taking the break kind, so a chain can use `Doc::SoftLine` (nothing when flat). Same comment handling (`eol_before`, break, `all_before` at the `.`); pushes nothing at depth 0. Files: `pipeline/fmt/mod.rs`. Check: `just compile`.
3. **Format chains.** `Formatter::chain(&mut self, e: &Expr) -> Option<Doc>` in `constructs/functions/fmt.rs`: walk the `Call{func: Field}` / `Field` / `Index` spine into head + links; `None` unless depth > 0 and at least two method calls; else `group([head, (soft-break at dot, ".name", args list)...])`, dot found with `find(base.span.end, name.span.start, ".")`, args via `self.list("(", ")", args, ...)` + `f.arg`. Don't call `self.expr` on spine nodes. The `ExprKind::Call` arm in `expr_kind` tries `self.chain(e)` first. Update the module doc in `fmt/mod.rs`. Check: `just compile`, `just test-fmt`.
4. **Tree-sitter.** Corpus case with a leading-dot chain inside parentheses in `editors/tree-sitter-ouro/test/corpus/expressions.txt`; fix `scanner.c`/`grammar.js` only if it fails. Check: `just grammar`, `just test-editors`.
5. **Fixtures.** `tests/fmt/chains.in.ouro` / `.out.ouro` covering: long chain in `x = (...)` that breaks; short multi-line chain that joins; long chain at depth 0 (only args break); single long method call (only args break); chain as a call argument; heads `self.items` and `f(x)`; trailing `[0].name` after a call; end-of-line and own-line comments between links; a lambda argument that still breaks inside a broken chain. Write `.out` by hand. Also a pass fixture `tests/fixtures/lists/pass/method_chain_lines.ouro` (+ `.stdout`) with a canonical broken chain over 88 columns flat. Check: `just test-fmt`, `just test-construct lists`.
6. **Docs.** `docs/decisions.md`: "**Decided** (2026-12-06, OURO-22)" entry after the list-methods section stating decisions 1–3. `docs/guide.md`, "Lambdas and list methods": one sentence plus an example (over 88 columns flat). Check: `just test`.

## Out of scope

- Adding parentheses around a long chain at depth 0.
- Keeping user line breaks in short chains.
- UFCS / chaining user functions.
- Neovim indent queries for continuation lines.
- LSP changes.
