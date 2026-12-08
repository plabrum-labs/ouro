---
name: extending-the-compiler
description: How to change the Ouro compiler, runtime and shipped libraries: adding or changing a language feature, a diagnostic, codegen, a shipped .ouro library module, a macro, or the Rust escape hatch (rust.T, rust_call). Use before editing anything under compiler/, runtime/ or builtins/, and when debugging an internal compiler error or generated Rust that fails to build.
---

# Extending the compiler

Read `CLAUDE.md` (principles, tests, commands) and `compiler/src/CLAUDE.md` (layout, pipeline, lowering, macros) first. For macro and library work, `compiler/src/constructs/macros/PLAN.md` is the plan. To write the Ouro side, use the `writing-ouro` skill.

Principle 8 decides where code goes: a feature belongs in an Ouro library unless it can't be written in Ouro. If library code is painful to write, the fix is a better Ouro primitive, not moving the library into the compiler.

## Where things are

- A construct's code is in `compiler/src/constructs/<name>/`: `parse.rs`, `check.rs`, `codegen.rs`, `fmt.rs`, `lsp.rs`, `tests.rs`. Older code that mixes constructs is in `pipeline/`. If the folder doesn't have it, `grep -rn` for the error message or the `ExprKind` variant.
- What the checker records for later stages is in `pipeline/sema/typed.rs`: `expr_types`, `calls` (a `CallKind` per call span: `Method`, `ListMethod`, `BoundHook`, ...), `coercions`, `loc_fns`. Names are in `typed.res.uses` (a span to a `Res`).
- Shipped Ouro modules are `driver/source/library/*.ouro`, registered in `driver/source/library.rs` `MODULES`. The `ouro_testlib*` modules are test-only.
- The runtime crate (`ouro_rt`) is `runtime/src/`. The `orm` feature (SQLite) is switched on when the generated Rust mentions an ORM path (`driver/build/mod.rs` `uses_orm`).

## A feature is done when

1. the parser parses it (`parse.rs`), and holes work inside `quote:` where it makes sense;
2. the checker types it, with diagnostics that say what to write instead (`check.rs`);
3. codegen lowers it (`codegen.rs`; the lowering table is in `compiler/src/CLAUDE.md`);
4. the formatter prints it (`fmt.rs`; cases in `pipeline/fmt/cases/`, `just snapshots` then review the diff);
5. the tree-sitter grammar parses it (`editors/tree-sitter-ouro/grammar.js`, then `just grammar` and commit the generated `src/`);
6. the language server hovers and navigates it (`lsp.rs`);
7. an example uses it (extend an existing one in `examples/`), so the smoke test covers it.

Then update the tables in `.claude/skills/writing-ouro/SKILL.md`.

## Tests

Unit tests only, in the `tests.rs` of the folder whose code they test. One test per rule. Assert the exact message, type or text. Before keeping a test, break the code and watch the test fail. Never build or run an Ouro program from a test. The full rules are in `CLAUDE.md`.

Useful shapes:

- **Errors of an in-memory project** (needed for imports and shipped modules): build a `ProjectSpec` with one `/proj/main.ouro`, a `read` closure over a `HashMap`, and call `crate::check_project` or `crate::analyze_project`. Copy from `constructs/models/tests.rs`.
- **Single-file errors** without the module graph: `pipeline::sema::checker::tests::diags(src)`.
- **Generated Rust**: `analyze_project`, then `crate::pipeline::codegen::generate(&a.program.module, &a.typed, &map)`, and assert on a substring (`constructs/lending/tests.rs`).
- **Break-it check**: back up a file, change one line with `sed`, run `just test <name>`, restore it.

`just test [filter]` while working, `just ci` before committing, and `just examples` after codegen or runtime changes (slow, not part of ci). Run `just fix` if lint fails on formatting.

## Debugging

- **Internal compiler error**: `OURO_ICE_DETAILS=1 RUST_BACKTRACE=1 cargo run -q -p ouro -- run file.ouro` shows the panic location.
- **"Generated code failed to build"**: the rustc errors are in `.ouro/build/<name>_<hash>/build.log` next to the program, and the generated code is in `src/main.rs` beside it.
- To try something, write a small program in the scratchpad and `just run` it. There's no command that prints a macro's expansion. Debug a macro by returning `error(node, "DEBUG " + ...)` with what you want to see, then restore it.

## Shipped library modules and the escape hatch

- `rust.T` types are only allowed in shipped modules. Each one must be in `NAMES` (`constructs/rust/mod.rs`) and exported by `runtime/src/rust.rs`. Opaque runtime types need `impl Nullable` (see `runtime/src/orm_glue.rs`).
- `rust_call("mod::f", args...)` becomes `::ouro_rt::mod::f(args)`. Its result type comes from context: a `return`, an annotated binding or a statement.
- Arguments are passed as Ouro's own representations: `str` is `Str` (`Rc<str>`), `list[T]` is `List<T>`, a `record X(base)` is its base. Write runtime glue to take `Str`/`List`, not `String`/`Vec`.
- An empty `[]` passed straight to `rust_call` has no type and crashes codegen. Bind it first: `none: list[Value] = []`.
- A runtime function whose name ends in `_at` takes a trailing `&Loc`. Every Ouro function that reaches it gets a hidden `__loc` parameter (`typed.loc_fns`). Callers pass their own location, or `__loc` if they have one. That covers functions, methods, properties and lenders, but not function values or contract hooks.
- After editing a shipped module that has macros, run `just builtins` **twice**, then `just test`. A unit test fails when `builtins/src/generated.rs` is stale.

## Writing macros (shipped or user)

What a macro gets is described in `driver/source/library/macros.ouro`: `Use` (`name`, `on`, `args`, `params`, `settings`, `functions`, `fields`, `returns`, `body`, `syntax`), `definition(name)`, `collect(target, item)` and `error(node, msg)`. Build code with `quote:`, using `{x}` and `{..xs}` holes. Read `orm.ouro` and `macros.ouro` (the `show`, `eq` and `json` derives) for working macros.

Gotchas, each of which cost time in G4:

- **Holes go in names, types, expressions and patterns only.** Not in parameter lists, record members, or a `property` name. Build those nodes by hand: `Syntax(kind=Kind.X, text=..., children=[...], at=...)`. A declaration node has exactly 18 children (`constructs/macros/encode.rs` `mod slot`). With the wrong count the decoder rejects it, sometimes without a message.
- **`quote: {n} = v` is a keyword argument (`n=v`), not a binding.** For a top-level constant, build a `Kind.Value` node with the initializer in slot 8.
- **Hygiene renames top-level `def`/`value` names a quote declares** (`table` becomes `table__5`), so outside code can't call them. A name that comes from a hole is kept: write `def {"table"}()`. Parameters aren't renamed.
- **A name means what it means in the file its node's `at` points into.** `at=-1` (hand-built or quoted in the macro) resolves in the macro's module. A position from the use (`use.syntax.at`, `f.syntax.at`) resolves in the user's module, which is how generated code names the user's types. Errors and traps also report at that position, so wrap calls the user should see an error at in one placed at the use.
- **`definition()` wants a `Kind.Name` node**, not a type node (`Kind.TName`). It reads imported modules and the current module. A use that reads a later declaration in its own module waits until that one is expanded.
- **`collect(target, item)`**: the item is spliced into the target value's module, so it can't name the user's types. Collect plain data (strings).
- **Errors in macro-made code are hidden when the program has errors of its own** (`drop_derived_cascades`). Test each error case on its own.
- **Language limits that shape a macro's output:** functions have no parameter defaults (a parameter with a default isn't even bound); record methods need `self` unless they're contract hooks or a macro made them; there are no generic methods; record field defaults must be constants.
- **Ouro has `join`, `range`, `x in xs` and list patterns** (`case [first, *rest]`). Check the `writing-ouro` built-ins before hand-writing a helper.

When one of these is fixed (see the primitives plan), delete it here in the same change.
