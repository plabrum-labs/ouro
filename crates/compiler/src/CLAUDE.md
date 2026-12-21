# The compiler

## Layout

- `main.rs`: CLI entry only. `lib.rs`: crate map and the entry points (`check_file`, `compile_file`, `format_source`, `analyze_project`).
- `driver/`: runs the pipeline and holds what every stage shares: `cli.rs`, `build/` (the generated Cargo project, rustc, the `Checked` probe), `source/` (files, module graph; `source/library.rs` embeds the shipped modules from `library/`), `diag/`, `span.rs`, `stack.rs`.
- `pipeline/`: the stages, machinery and dispatch only: `lexer/`, `parser/`, `tree.rs` (reading the syntax tree), `sema/` (types, resolve, infer, checker, flow, exhaust, unused, `known.rs`), `codegen/`, `fmt/`.
- `constructs/<name>/`: one folder per language construct, holding its parse, check, codegen, fmt and lsp code.
- `lsp/`: the language server (`analysis`, `builtins`, `project`, `rpc`, `nav/`).

Older code that mixes constructs is still in `pipeline/`. If a construct's folder doesn't have it, grep `pipeline/`.

The shipped libraries (`orm`, `web`, `deps`, `regex`, ...) are Ouro in `library/` at the repo root; much of their API is `...` stubs still to be written. `library/core.ouro` is the implicit module every file sees (`bool`, `int`, `float`, `str`, `list` and `dict` as records over Rust values, `Outcome`, `Show`, `Eq`, `Ord`, `Field`, `Iterable`, the operator, conversion, `Index`, `Slice`, `Contains`, `Display`, `Sized` and `Sum` contracts, and the functions `print`, `len`, `sum`, `max`, `min`, `range`, `parse_int`); the compiler finds the few names it relies on through `pipeline/sema/known.rs`. `library/dates.ouro` (`Date`, `DateTime`, `Weekday`, `now`) is implicit too, after the user's modules and before core. `str`, `list`, `dict` and the built-in functions are core's; the compiler keeps only `Type::List`/`Type::Dict` as type constructors and the `Builtin` entries for `replace`, `collect`, `definition`. `T: Ord` is satisfied structurally (`Typed::is_ord`: Rust values that order, tuples of `Ord`, records over an `Ord` value) or by a record or enum that declares `implements Ord` (which requires it to print: `Display`, so `T: Ord` values stay printable), which codegen gives `PartialOrd` and the runtime `Key` through its `compare` (`ord_impls`).

## A construct folder

Files exist only if the construct needs them: `mod.rs` (a doc comment of a few lines: what the construct is), `parse.rs` (`impl Parser`), `check.rs` (`impl Checker`), `codegen.rs` (`impl Gen`), `fmt.rs` (`impl Formatter`), `lsp.rs` (hover and navigation special cases), `tests.rs`.

New construct code goes in its folder, not in `pipeline/`. A new construct gets a new folder.

## Pipeline

```
lex       tokens and spans; INDENT/DEDENT; implicit line joining in brackets
parse     a syntax tree per file (`syntax/`, the `ouro_syntax` crate)
modules   the module graph from the directory tree; import cycles rejected
expand    macro uses run and replaced by what they return
resolve   every name to a DefId; `private` enforced
check     a type for every expression; coercions and narrowing made explicit
analyze   return paths, discards, exhaustiveness (Maranget), contract conformance, Eq
codegen   typed program to Rust source plus a Cargo project in `.ouro/` next to the program
build     cargo, sharing one target dir (`$OURO_TARGET_DIR`, default `~/repos/ouro-target`)
```

Every stage returns its output and its diagnostics, and keeps going after an error, so one run reports every independent error and the language server always has a tree, even for half-typed code. Every node carries a `Span { file, start, end }` in bytes; line and column are computed only when rendering. Generated code carries the span of the source it came from.

## Lowering to Rust

| Ouro | Rust |
|---|---|
| `int`, `float`, `bool`, `Date`, `DateTime` (core and dates records over `rust.i64`, ...) | `i64`, `f64`, `bool`, `ouro_rt::Date`, `ouro_rt::DateTime` |
| `str` (a core record over `rust.Str`) | `Rc<str>` |
| `None`, `T \| None` | `()`, `Option<T>` |
| `list[T]` (a core record over `rust.List[T]`; `Type::List` stays the type, its members come from core via `Typed::decl_of`) | `ouro_rt::List<T>` over `Rc<[T]>` |
| `dict[K, V]` (a core record over `rust.Dict[K, V]`, like `list`; `K: Eq` is declared on the record, allowed in shipped modules only) | `ouro_rt::Dict<K, V>`: an `Rc` of the entries in order plus a hash index |
| record `R` | `r_R`, a struct around an `Rc` of the field struct `d_R`; methods are its associated fns |
| `record N(Base)` | erased to `Base`; the distinction exists only in the checker |
| enum `E` | `e_E`, a struct around an `Rc` of the Rust enum `d_E` with variants `c_<Case>` |

- Values are immutable, so sharing is free: a copy is an `Rc` increment. Ouro names get prefixes (`f_`, `v_`, `r_`), so they never clash with Rust keywords or the compiler's `__` names.
- **Errors** are early returns; nothing unwinds. One crate-level `enum __Raised` has a variant per error type; a function that can raise returns `Result<T, __Raised>`. A failing call is a `match` that propagates with `return Err(e)` or `break 'label Err(e)` out of the innermost `try`. `main` can't raise.
- **Tail calls**: a self call in return position makes the function a `loop` with `mut` parameters. The only mutation in generated code.
- **Traps**: `int` arithmetic is core's methods over `ouro_rt` functions named `*_at`, which take a static `Loc` of the operator and print `runtime error: integer overflow at file.ouro:14:12`.
- **Lending** (`-> T lends`, `yield`, `with`): the lender takes the borrower as a closure; cleanup is the code after `yield`. See `constructs/lending/`.

## Macros

`constructs/macros/`. The expand stage runs on the linked program, module by module, until no macro use is left: top-level uses (`word name [on x] [(...)] [-> T] [: block]`, parsed in `macros/use_parse.rs`; a block whose first line is `name: T` is record fields), expression and method-position uses of imported macros, `and`/`or`/`elif` (shipped macros, no import needed), and `contract C(derive=m)`, which runs `m` for each type implementing `C` and splices the `def`s it returns as methods.

- What a macro author sees is in `library/macros.ouro`: `Syntax` (`kind`, `text`, `children`, `at`), `Use`, views (`Param`, `Setting`, `Def`, `FieldDef`, `Definition`), `error(node, msg)`, `definition(name)`, `collect(target, item)`. Code is built with `quote: expr` (one line, an expression) or `quote name:` and a block (a statement shaped like `def`; a block after `=` or `return` is an error), with `{x}` / `{..xs}` holes (in names, parameter lists, types, members, keyword arguments) and with builders (`Syntax.name`, `Syntax.dotted("a.b")`, `Syntax.fresh(name)` (a new local name that can't collide with quote renames: bind it in one quote, read it in another), `Syntax.call`, `use.as_def()` with `.renamed`, `.with_params`, `.with_returns`, `.with_body`, `use.as_record(...)`), so a macro never touches a declaration's slot positions.
- One schema, `crates/syntax/src/schema.rs`, defines every node kind and its parts (views, builders, `validate`); `just syntax` writes `Kind` and the part positions into `macros.ouro`. The parser builds that tree, expansion rewrites it, and every later stage reads it through the views. The boundary (`boundary.rs`) sends a use's nodes to the macro and checks what it returns against the schema. Received nodes get fresh span marks; the `expansions` table maps them back to the macro for messages.
- Shipped macros are compiled into the compiler: `just builtins` writes `crates/builtins/src/generated.rs`, and a unit test fails when it is stale. A user's macro library is built into its own program under `.ouro/macros/`, run as one process per compile talking JSON lines, with a 10 second limit. The language server builds it in the background.
- Hygiene: locals a quote binds are renamed `name__N`; names it declares at the top level or as members keep their names. Free names in a library's quote resolve in the macro's module, and `Syntax.name(...)` and nodes taken from the use in the user's. The outermost expression an expression macro returns reports at the use.
- `just builtins` reruns until `crates/builtins/src/generated.rs` is stable: the compiler expands the shipped modules with the macros it was built with.
- `definition(x).use` is the macro use as written that made the top-level name `x` (`Definition.use`; `Use.word` is its macro; a name only a use declares has `kind == Kind.Use`). The compiler keeps it in `made_by` per module and answers `definition` with a `Pair`; a name in a reply is looked up in the module its node was written in.
- `Syntax.blame(expr, at=node, note=...)` wraps `expr` so that a type error the checker finds inside it is reported at `node` with the note (`Kind.Blame` is wire-only: `Dec::take` unwraps it, marking the spans of `expr`; `blame_diagnostics` moves the errors).
- Type questions go to the checker on the generated code; a macro doesn't check types itself.
