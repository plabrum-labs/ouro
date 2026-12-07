# Compiler Architecture

This document describes how the Ouro compiler is built and how each language
decision in `decisions.md` is lowered to Rust. `v0.md` and `v1.md` say *what*
each milestone delivers. This document says *how*.

v0 (core language and tooling) and v1 milestones 2–3 are specified in detail.
v1 milestones 4–6 are sketched, because they depend on decisions that have
deliberately been deferred. The tooling approach follows rust-analyzer and
Astral's Ruff and ty (see `v0.md`).

Several sections end with **Needs decision** callouts. These mark places where
the lowering cannot be written down without a language decision that has not
been made yet. They are collected again at the end of this document.

## Goals and non-goals

**Goals**

- Every user-facing error comes from the Ouro compiler and points at Ouro
  source. If rustc ever rejects generated code, that is a bug in Ouro, and it
  is reported as an internal compiler error.
- Generated Rust only has to be correct. It is not a public API and does not
  need to be readable.
- Each compiler stage can be tested on its own, without running later stages.
- Runtime traps report an Ouro file and line, not a Rust location.

**Non-goals for v0 and v1**

- Incremental compilation or parallel compilation. The language server
  rechecks the whole project on each change. Every stage is a pure function of
  its inputs, so an incremental framework such as Salsa (used by
  rust-analyzer and ty) can be added later.
- Optimizing the generated code beyond what rustc does on its own.
- Any user-visible Rust: no interop, no embedding.

## Repository layout

v0 uses one compiler crate and one runtime crate in a Cargo workspace.
Split the compiler into more crates only when compile times or boundaries
demand it.

```
Cargo.toml                 # workspace
compiler/                  # crate `ouro` (binary + lib)
  src/
    main.rs                # CLI entry only: check | fmt | lsp | run | build | emit
    lib.rs                 # compile(project) -> Result<RustProject, Diagnostics>
    driver/                # what runs the pipeline, and what every stage shares
      cli.rs               # the commands
      build/               # writes the generated Cargo project, runs rustc
      source/              # file -> module graph, import resolution, cycles
      diag/                # Diagnostic, rendering
      span.rs              # FileId, Span, SourceMap
      stack.rs             # large-stack thread for deep recursion
    pipeline/              # the stages: machinery and dispatch only
      lexer/               # tokens with INDENT/DEDENT, numbers, strings
      ast/                 # untyped syntax tree, every node has a Span
      parser/              # resilient recursive descent + precedence climbing
      sema/
        types.rs           # Type representation, subtyping, substitution
        info.rs            # RecordInfo, EnumInfo, FuncSig, ContractInfo
        typed.rs           # the typed tables that codegen reads
        infer.rs           # type-argument inference, unification
        resolve/           # names, scopes, visibility, imports, cycles
        checker/           # bidirectional type checker core
        flow.rs            # narrowing
        exhaust.rs         # match exhaustiveness and reachability
        unused.rs          # unused-binding warnings
        prelude.ouro       # the prelude, written in Ouro
      codegen/             # typed tables -> Rust source: emitter, helpers, mangling
      fmt/                 # formatter core: AST + comments -> canonical source
    constructs/            # one folder per language construct (records, enums,
                           # contracts, functions, matching, ...); each holds
                           # its parse.rs, check.rs, codegen.rs, fmt.rs, tests.rs
    lsp/                   # language server over stdio (shares everything above)
  tests/                   # runners: fixtures, fmt, lsp, editors, examples, ...
runtime/                   # crate `ouro_rt`, linked into every program
  src/                     # lib.rs, arith, strings, lists, dates, show
editors/
  tree-sitter-ouro/        # grammar.js, src/scanner.c (indentation), queries/
    queries/               # highlights.scm, indents.scm, folds.scm
  nvim/                    # documented Neovim setup
tests/
  fixtures/<construct>/pass/   # .ouro + .stdout: expected program output
  fixtures/<construct>/fail/   # .ouro + .stderr: expected diagnostics (snapshot)
  fixtures/<construct>/trap/   # programs that stop at runtime
  fixtures/<construct>/warn/   # programs that compile with warnings
  fmt/                     # NAME.in.ouro and NAME.out.ouro formatter cases
```

`layout.md` explains why the compiler is cut this way and the rules for
where code goes. Language rules for one construct (parsing, checking,
code generation, formatting) live in that construct's folder. The stage
folders hold only what every construct shares.

## Pipeline

```
source files
  → lex          tokens + spans (INDENT/DEDENT, implicit line joining in brackets)
  → parse        AST per file
  → modules      module graph from the directory tree; import cycles rejected
  → expand       macro uses run and replaced by what they return (see Macros)
  → resolve      every name → DefId; visibility (`private`) enforced
  → check        types for every expression; coercions and narrowing made explicit
  → analyze      exhaustiveness, contract conformance, Eq derivation
  → desugar      posting, except, elif, comprehensions → core IR
  → codegen      typed IR → Rust source + Cargo project
  → cargo build  (internal) → native binary
```

Each stage returns its output *and* a list of diagnostics, never one or the
other. Every stage keeps going after an error, so a single run reports as many
independent errors as possible, and the language server always has a tree to
work with, even for half-typed code.

## Spans and diagnostics

- Every token, AST node, and IR node carries a `Span { file: FileId, start, end }`
  with byte offsets. Line and column are computed only when a diagnostic is
  rendered.
- A diagnostic has a message, a primary span, optional secondary labels, and
  notes. For example, "`Invoice` is not `Eq` because field `rule` is not `Eq`"
  has its primary label on `implements Eq` and a secondary label on the
  offending field.
- Code produced by desugaring carries the span of the source it came from. An
  error inside an expanded `posting` points at the `posting` declaration or
  hook, as milestone 3 requires.
- Rendering follows the rustc/Elm style: a header, `file:line:col`, the source
  line, and a caret underline.

## Lexer

- Indentation produces `INDENT` and `DEDENT` tokens from a stack of indent
  widths. Tabs used for indentation are an error. Blank lines and lines that
  contain only a comment produce no tokens.
- Newlines inside `()`, `[]`, and `{}` are ignored, as in Python.
- String literals use `"` or `'` with Python escapes. An f-string is lexed into
  literal pieces and embedded expression source with spans. The parser then
  parses each embedded expression with a sub-lexer that starts at the right
  offset, so diagnostics inside an f-string point at the correct column.
- Keywords are lexed as their own tokens. Unsupported Python keywords (`while`,
  `for`, `class`, `lambda`, `global`, ...) are reserved and produce guiding
  errors. `+=` and the other augmented assignments are lexed specifically so
  the parser can say "bindings are immutable".
- Integer literals that do not fit in 64 bits are a lexer error.

## Parser

Recursive descent for declarations and statements, with precedence climbing
for expressions. The parser is hand-written and **resilient**, following
matklad's approach for rust-analyzer: it never stops at the first error.

- **Recovery points:** when a statement fails to parse, the parser records an
  error and skips ahead to the next line at the same or a lower indentation,
  then carries on. A broken declaration header skips to the next top-level
  declaration. Indentation makes these recovery points cheap and reliable.
- **Error nodes:** the skipped region becomes an `Error` node with a span.
  Later stages treat an `Error` node as "unknown type" and report nothing more
  about it, so one typo does not cascade into many diagnostics.
- **No incremental parsing.** Each change reparses the whole file, which is fast
  enough.
- **Comments** are not stored in the AST. The lexer keeps them in a side table
  of tokens with spans, and the formatter attaches each comment to the nearest
  node, as Ruff's formatter does.

**Declarations share one header shape.** Supporting library-defined keywords
later depends on this:

```
<head> Name[TypeParams](params) -> Type:      # def, property, posting, action
<head> Name[TypeParams] <relation> Target:    # record ... implements Eq, module ... implements C
<head> Name[TypeParams]:                      # record, enum, contract
<head> Name(Type) <relation> Target:          # record that wraps a value, body optional
```

In v0 and v1 the set of head words is fixed (`def`, `record`, `enum`,
`contract`, `module`, `property`, `type`, `posting`). The AST
nevertheless represents a declaration as a generic `Decl { head, name,
type_params, params, ret, relation, body }`, so that a later library-defined
form needs no new parser rule.

**Expression precedence**, from lowest to highest:

| Level | Operators |
|---|---|
| conditional | `a if c else b` |
| or | `or` |
| and | `and` |
| not | `not` |
| comparison | `== != < <= > >= is` (not chained) |
| additive | `+ -` |
| multiplicative | `* / // %` |
| unary | `-` |
| power | `**` (right-associative) |
| postfix | call `f(...)`, field `x.f`, index `x[i]` |
| atom | literal, name, `( )`, `[ ]` list or comprehension, f-string |

**Statements:** binding (`x = e`, `x: T = e`), `return`, `if`/`elif`/`else`,
`match`/`case`, `raise`, `try`/`except`, an expression statement (calls only),
`pass`, and the `except` binding (`x = e except err: block`). A `def` header
can end with `raises E1 | E2` after its return type.

**Patterns** are parsed with their own small grammar:
- a literal, `None`, `_`, or a lowercase binding;
- a capitalized constructor, optionally with sub-patterns (`Circle(r)`,
  `Rect(width=w)`, `Invoice(state=Draft)`);
- a tuple, an or-pattern (`A | B`), `p as name`, and a guard (`if cond`).

The capitalization rule is applied in the parser: a capitalized name in a
pattern is always a constructor reference, and resolving which constructor it
names happens later.

## Modules and name resolution

- The project root is the directory passed to the CLI. Each `.ouro` file is
  a module, and its dotted path comes from its relative path
  (`ledger/rules.ouro` becomes `ledger.rules`).
- The module graph is built from imports. Cycles are reported with the full
  cycle path. Modules are then checked in topological order.
- Every declaration gets a `DefId`. Resolution maps every name use to a
  `DefId` or a local binding. It also enforces:
  - `private` declarations and fields are visible only inside their file;
  - no binding may shadow a name that is already visible (current rule);
  - capitalized pattern names must resolve to a constructor of the
    scrutinee's type. That check is finished in `check`, because it needs the
    scrutinee's type.
- Library modules are Ouro files embedded in the compiler
  (`driver/source/library/`). `analyze_project` falls back to them when an
  import names no project file, so a project file of the same name wins. Their
  source-map path is `<ouro>/name.ouro`. The only one so far, `ouro_testlib`, is
  test-only: it exists when `cfg!(test)` or `OURO_TEST_LIBRARY` is set. For
  navigation, the language server writes the library file to a temp dir and
  uses that file's URI. `checks` is the first shipped one. `ouro_regex` is an
  internal module (the built-in `full_match`) that only library files can
  import: files loaded from the library carry `library: true` on `ParsedFile`
  and `ModuleInfo`, and the import resolver refuses it elsewhere.
- The regex engine is `runtime/src/regex.rs`. It parses the pattern into a small
  tree and simulates all paths at once, so there is no backtracking and no
  exponential time. The pattern is recompiled on every call.
- Built-in names (`print`, `len`, `sum`, `replace`, `None`,
  `Eq`, `Ord`, `Hash`, `list`, `tuple`, `Date`) live in an implicit prelude
  module.
- The no-shadowing check runs here: a new binding may not reuse any visible
  name (a local, parameter, import, top-level name, or built-in). Sibling
  branches are separate scopes, so each may bind the same name.

## Types

```rust
enum Type {
    Int, Float, Bool, Str, None,
    Optional(Box<Type>),                 // T | None; never nested (constructor flattens)
    List(Box<Type>),
    Tuple(Vec<Type>),
    Named(DefId, Vec<Type>),             // record, enum, contract value
    Param(TypeParamId),                  // generic parameter inside a definition
}
```

- `Optional` is built through a constructor that flattens: `optional(Optional(t))`
  returns `Optional(t)`, and `optional(None)` returns `None`. A nested optional
  therefore cannot exist.
- Aliases (`type X = ...`) are expanded during resolution and never appear in
  `Type`.
- A record that wraps a value (`record InvoiceId(str)`) is `Named(def)`, and
  its definition records the wrapped base type (which may itself be such a
  record).
- **Flattening and generics.** When a generic `T` is instantiated with an
  optional type, `T | None` still flattens, so `first[int | None]` returns
  `int | None`. In the generated Rust, the same function produces
  `Option<Option<i64>>`. The checker records each such instantiation, and
  codegen inserts a `.flatten()` at the call site, so values stay single-level
  outside generic bodies.

### Subtyping

The checker has exactly one subtyping relation, `S <: T`:
- reflexivity;
- `T <: T | None`;
- a record that wraps a value is **never** a subtype of its base type:
  `InvoiceId` to `str` requires an explicit `.value` (hierarchies of distinct
  types are deferred);
- `list`, `Optional`, and `tuple` are covariant. This is safe because they are
  immutable.

Every place where `S <: T` is used with `S ≠ T` becomes an explicit `Coerce`
node in the IR. Because records that wrap a value erase to it (see Lowering), most
coercions generate no code at all. The only coercion that generates code is
wrapping a value into an `Option` (`Some(...)`). Explicit conversions such as
`InvoiceId("inv-1")` and `id.value` also generate no code.

### Checking strategy

The checker is bidirectional:
- **Check mode** pushes an expected type down. It is used for function
  arguments, annotated bindings, `return` values, record fields, and list
  elements when the expected element type is known.
- **Synthesize mode** computes a type bottom-up, for unannotated bindings and
  operands.

Local inference never crosses a function boundary, because signatures are
always annotated. The exception is `posting` hooks: their signatures are copied
from the contract before the body is checked. Any annotation the author does
write is checked against the contract's signature.

An empty list literal is checked against its expected type. With no expected
type, it is an error that asks for an annotation. This is also what gives
`sum([])` its `0` or `0.0`.

**Generic calls** infer type arguments by unification on exact types. Distinct
types are preserved, so in `same[T](a: T, b: T)`, passing an `InvoiceId` and
an `OrderId` is an error that names both types.

### Narrowing

The checker tracks, for each block, a map from *narrowable paths* to a
narrowed type. A narrowable path is a local or a path through *stored* fields,
such as `invoice.state`. A path that goes through a computed property is never
narrowable, because each access recomputes it.
- `if x is None: <exits>` narrows `x` to `T` for the rest of the block.
- `if x is not None:` narrows `x` inside the branch.
- `case` arms narrow the scrutinee path inside the arm.

Everything in Ouro is immutable, so a narrowed path stays valid until the end
of its scope. No invalidation analysis is needed. In the IR, a narrowed use
becomes an `Unwrap` node whose correctness the checker has proved, so the
generated `unwrap` can never fail.

## Macros

The expand stage (`constructs/macros/expand.rs`) runs on the linked program,
module by module in dependency order, until no macro use is left:

- a top-level use `word name [on x] [(...)] [-> T] [: block]` whose `word`
  is a macro imported with `from lib import word`;
- `a and b`, `a or b`, and an `if` with `elif`s, which the `and`, `or` and
  `elif` macros of the shipped `macros` module turn into conditionals and
  nested `if`s (they need no import);
- records and enums that implement a contract for types: each default hook
  they don't write is copied in with `Self` made the type, and when the
  contract names `derive=m`, the macro `m` runs with `use.on` set to the type
  and the `def`s it returns become methods (`derive.rs`, `unroll.rs`). A
  method written by hand is listed in `definition(X).methods` and skipped.

### What a macro author sees

Everything a macro needs is in the shipped `macros` module
(`driver/source/library/macros.ouro`), written in Ouro:

- `Syntax`, the one general node: `kind` (the enum `Kind`), `text`,
  `children`, `at`.
- `Use`, what a macro is given: `name`, `on`, `params`, `settings` (`x=e`
  in the parentheses and `x = e` lines in the block), `functions` (the
  block's `def`s), `returns`, `body`, plus `args` and `rest` for the
  operator and clause macros. `use.setting("x")` and `use.function("run")`
  find one by name.
- Views over `Syntax`: `Param`, `Setting`, `Def`, `Field`, and
  `Definition`, which `definition(x)` returns (`fields` for a record). Each
  keeps its node in `syntax`.
- `error(node, message)`, `definition(name)` and `collect(target, item)`.

A macro is `macro m(use: Use) -> Syntax`, `-> None` (it adds nothing to the
code, only to compile-time lists) or `-> Syntax | None`. The compiler
encodes the use as a `Syntax` node, and the macro library's `expand` calls
`use_of` on it to build the `Use`.

A hole takes code or a plain value, and its place decides what a plain
value becomes: a `str` is a name where a name goes and a string literal
elsewhere; an `int` or `bool` is a literal; `Syntax` and the views are
spliced as code; `{..xs}` spreads a list of any of these. `collect` takes
the same. Codegen gives each of these types an impl of the `__Quote` trait,
which turns it into a runtime node; a plain value's node has `at =
PLAIN` (and a `str` the kind `$str`), and `fill` gives it the hole's place.

### Encoding, running, decoding

The compiler encodes the use (`encode.rs`), runs the macro, and decodes the
result (`decode.rs`). `at` says where a node came from: an index into the
use's spans, or for a node a `quote:` made, `-1 - offset` of the quote in
the macro's file. Decoded nodes get spans with fresh marks (`Span::mark`),
so the checker's span-keyed tables never collide; the `expansions` table
maps them back to the macro for messages. A user node handed back unchanged
is restored as its original AST.

The built-in macros are compiled into the compiler: `just builtins` writes
their Rust to `builtins/src/generated.rs`, and a test fails when it is
stale. A library's macros are built into a program of their own, kept in
`.ouro/macros/<lib>_<hash>/` by the hash of their Rust (a new build removes
the library's older ones), and run as one process per compile that talks
one JSON node per line: `expand` in, `result` out, with `definition`
requests answered by the compiler in between. While it serves, the
program's `print` goes to stderr. A macro has 10 seconds. The language
server doesn't wait for a build: it starts it on a thread of its own, and
the uses stay unexpanded until it is done.

### Hygiene

Both ways:

- `ouro_rt::macros::fill` renames what a quote binds (locals, loop and
  pattern variables, lambda parameters, and the `def`s and values at the top
  of a quote) to `name__N`, so a quote can't capture or shadow the user's
  names. Each is renamed only within its scope: a local from its binding to
  the end of its function, a comprehension or lambda variable inside it.
  Parameters and methods of declarations a quote makes keep their
  names: callers pass them by name.
- Code a library's quote wrote gets spans in the macro's file, so its free
  names resolve in the macro's module (`resolve.rs`): a `web` macro can
  emit `Route(...)` without the user importing `Route`. A local is seen
  only by code from the same file. Types resolve by their span's file the
  same way.

Node kinds, by what `children` holds:

| Kind | Text | Children |
|---|---|---|
| `int` `float` `str` `bool` `none` `name` | the literal or name | |
| `fstr` | | `fstr_lit` (text), `fstr_expr` [e, spec] |
| `call` | | func, `arg` (text: keyword or empty) [value]... |
| `field` | the field | base |
| `index` `binary` (text: op) `unary` (text: op) `paren` | | operands |
| `list` `tuple` | | items |
| `comp` | | elem, `comp_for` (text: var) [iter] / `comp_if` [cond]... |
| `cond` | | then, cond, otherwise |
| `lambda` | | params, ret, body |
| `t_name` `t_none` `t_union` `t_fn` `t_paren` | name | type arguments / parts |
| `let` | name | type, value, `except` (text: var) [block] |
| `return` `raise` `expr_stmt` `yield` (text) `pass` | | value |
| `if` | | `branch` [cond, block]..., else block or `absent` |
| `try` `match` | | body or scrutinee, `except_arm` / `case` [pattern, guard, block]... |
| `with` | var | call, block |
| `block` `stmts` | | statements (`stmts` is spliced) |
| `p_wild` `p_bind` `p_lit` `p_none` `p_ctor` `p_or` `p_as` `p_paren` `p_tuple` `p_list` | name | parts |
| a declaration (`def`, `record`, `macro`, `use`...) | name | 17 slots: doc, type params, params, return, lends, raises, relation, value, init, private, body, members, variants, form, on, args (an `args` node: an operator's operands, `elif`'s condition), rest (`elif`: the block after it, or `absent`) |
| `field` (a record member) | name | type, default, doc, private |
| `decls` | | declarations (spliced) |
| `error` | message | the node it is about |
| `absent` | | a missing part |

## Analyses after type checking

- **Return paths:** a function that returns a value must `return` on every
  path, while a `-> None` function may reach its end. A statement after one
  that always returns, such as a `match` in which every arm returns, is an
  unreachable-code error.
- **Discards:** an expression statement whose type is not `None` is an error
  unless it is written `_ = f()`.
- **Exhaustiveness and reachability** use Maranget's usefulness algorithm over
  constructors, `None`, literals, tuples, and list patterns (`[]` and
  `[first, *rest]`). A missing case is an error that
  lists an example value that is not covered. An unreachable arm is an error
  on that arm. Guards count as possibly failing.
- **Contract conformance:** every required hook and constant is present, every
  signature matches the contract after substituting type arguments, and no
  extra hook is declared that the contract does not have. Errors point at the
  implementation's declaration, or at the specific hook.
- **`Eq` derivation:** `implements Eq` on a record or enum requires every
  field type to be `Eq`. For a generic record, `Eq` is recorded as conditional
  on its parameters. Any use of `==` checks `Eq` on the operand type. `float`
  is not `Eq`, so a record that has a `float` field cannot implement `Eq`.

## Desugaring into the core IR

| Surface form | Core IR |
|---|---|
| `elif` chains | nested `If` |
| `x = e except err: block` on a call that can raise | `Let x = <e with errors caught> ...`, a labeled block whose `Err` runs the block, which is checked to diverge |
| `x = e except: block` on `T \| None` | `Let x = Match e { Some(v) => v, None => block }`, where the block is checked to diverge |
| `try: ... except ...:` | a labeled block that evaluates to `Err(error)`, then a `match`-style dispatch over the clauses (see Errors lowering) |
| list comprehension | `Comprehension { clauses: [For \| If], map }`, a single IR node so codegen can emit an iterator chain. Several `for` clauses become `flat_map` |
| `xs + ys` on lists | `ListConcat` |
| `return f(...)` where `f` is the current function | `TailCall(args)` |
| `posting X(Source): ...` | a `module X implements <contract>[Source]`, where `<contract>` is the contract the imported `posting` form identifies, plus a generated `X.descriptor` (see Contracts) |
| `property p(self) -> T` | a method that takes no arguments, and field-access syntax that resolves to a call |
| `replace(r, f=v)` | a `RecordUpdate` node. Resolution has already rejected private fields at this point |

## Lowering to Rust

### Errors lowering

Errors are early returns; nothing unwinds. The checker records every error
type used in a `raises` clause or a `raise`, or passed at an error-parameter
position (`Typed::error_types`). Raises sets are `Type`s: closed instantiations
of records and enums (`Problem[int]`, one variant each) and error type
parameters, which are opaque in generic code (`Typed::error_params`). A call's
set is the callee's declared set substituted with the call's type arguments
(`instances`, or the contract value's arguments for a hook); a call whose set
comes out empty (`E := None`) is recorded in `Typed::silent_calls`, not in
`raising_calls`. Codegen
emits one crate-level enum `__Raised` with a variant per closed error type, and
every function that can raise returns `Result<T, __Raised>` (functions that
can't are unchanged); the declared set decides, so a function that only
`raises E` is still fallible whatever `E` becomes. Because all of them share
one error type, "implementation raises a subset of its contract hook" and
"callee raises a subset of the caller" need no conversions. A trait
`__Error { raise, caught }` is implemented for each error type and for `()`;
error type parameters get a `+ crate::__Error` bound, and generic code raises
and catches through it. An error type that mentions type parameters
(`RuleFailed[E]`) is open: the function's item gets a
`where c_RuleFailed<t_E>: crate::__Error` clause (`Typed::error_bounds`),
including the open types of the callees it instantiates, to a fixpoint. After
every body is checked, `finish_errors` walks the calls from each function (and
each implementation's default hooks) and substitutes their type arguments;
every closed instantiation it reaches (`RuleFailed[Bad]`) joins
`Typed::error_types` and gets a `__Raised` variant. The walk doesn't follow
types nested deeper than `MAX_ERROR_DEPTH`, so polymorphic recursion ends. A silent call lowers to
`match c { Ok(v) => v, Err(_) => unreachable!() }`. A contract struct whose
parameter appears only in `raises` carries a `PhantomData` for it.

- A failing call is `match call { Ok(v) => v, Err(e) => <propagate> }`, an
  expression, so it works in any expression position. *Propagate* is
  `return Err(e)` at the function boundary, or `break 'label Err(e)` out of the
  innermost labeled block of an enclosing `try` body or one-line `except`.
- `raise v` wraps `v` in its variant and propagates; a bare `raise` propagates
  the error the handler caught.
- `try` is `let r = 'try: { body; Ok(()) };` followed by
  `if let Err(c) = r { 'h: { ... } }`. The handler tests each clause in turn,
  by error type and then the same pattern code `match` uses, and breaks out of
  `'h` after the clause body; clauses for error type parameters follow as
  `if let Some(p) = <E as __Error>::caught(&c)` tests in source order; if no
  clause matches, the error is propagated.
  Handler bodies are generated after the `try` target is popped, so their own
  failures go to the enclosing target.
- Labeled `break` can't cross a closure, so a comprehension that contains a
  failing call is lowered as nested `for` loops instead of an iterator chain.
- A contract value's hook field has type `fn(..) -> Result<R, __Raised>` when
  the contract's hook raises. An implementation that can't raise gets an
  adapter closure that wraps its result in `Ok`.
- Tail calls: a self call inside a `try` body of a function that can raise is
  an ordinary call (the `try` must still see its errors); elsewhere a self call
  in `return` position is still a jump.
- Runtime traps are separate: `__Raised` never reaches `run_main`, because
  `main` can't raise.

### Values

All Ouro values are immutable, so sharing is always safe. Values that are not
primitives are reference-counted, and a "copy" is just a reference-count
increment.

| Ouro | Rust |
|---|---|
| `int` | `i64` |
| `float` | `f64` |
| `bool` | `bool` |
| `str` | `Rc<str>` |
| `None` (as a type) | `()` |
| `T \| None` | `Option<T>` |
| `list[T]` | `ouro_rt::List<T>`, wrapping `Rc<[T]>` |
| `tuple[A, B]` | `(A, B)` |
| record `R` | `#[derive(Clone)] struct R(Rc<RData>)` |
| enum `E` | `#[derive(Clone)] enum E { V { f: T }, ... }`, with recursive payloads in `Rc` |
| record `N(Base)` | erased to `Base`; its methods are associated functions of an empty `struct N` |

- Every generated function takes its arguments by value and clones as needed.
  Clones are cheap: an `Rc` increment or a copy of a primitive.
- **Records that wrap a value are erased.** The distinction between types
  exists only in the checker. As a result, upcasts and covariant list coercions cost nothing,
  with no list mapping and no unsafe code. The trade-off is that generated Rust
  cannot tell `InvoiceId` apart from `OrderId`, which is fine because Rust is
  never the user-facing checker.
- `list` is backed by `Rc<[T]>` for now. Building a new list copies it,
  which is acceptable at ledger scale. A persistent vector can replace it
  later without changing the language.
- `list[T]`, `T | None`, and tuples are `Eq` when their elements are. This
  maps directly onto Rust's conditional `PartialEq` for `Rc<[T]>`, `Option<T>`,
  and tuples. Generated Rust derives `PartialEq` on user types only when the
  Ouro type `implements Eq`.
- `float` lowers to `f64`. Because `float` is not `Eq`, the checker never
  emits a `==` on it, whatever the outcome of the open question about float
  comparison.

### Functions and control flow

- `def f(a: A) -> R` becomes `fn f(a: A) -> R`. Names are mangled only to
  avoid Rust keywords (`r#type`) and runtime-reserved prefixes.
- `if` and `match` are Rust statements, and every `return` is an explicit
  Rust `return`.
- **Tail calls:** a function that contains a `TailCall` is wrapped in
  `loop { ... }`, and its parameters become `mut` in the generated code.
  A tail call evaluates every argument into temporaries, assigns them to the
  parameters, then `continue`s. This is the only place generated code
  mutates anything.
- `match` on an Ouro enum becomes a Rust `match`. The Ouro checker has
  already proved exhaustiveness. A wildcard arm is still emitted where needed,
  so rustc does not have to repeat the proof for literal patterns.
- A comprehension becomes
  `xs.iter().filter(|x| ...).map(|x| ...).collect::<List<_>>()`. Closures appear
  only in generated code here, not as Ouro values.
- `print(a, b)` becomes `ouro_rt::print(&[&a as &dyn Display, ...])`, using
  Python-style formatting: `True`/`False`, `1.0`, `None`.

### Lending and `with`

A lending def (`-> T lends`) lowers to a function that takes the borrower as
a type-erased closure and always returns `Result<(), __Raised>`, even without
`raises`. It is never turned into a tail-call loop.

```rust
fn f(params, __with: &mut dyn FnMut(T) -> Result<(), crate::__Raised>) -> Result<(), crate::__Raised> {
    let mut __lent = Ok(());
    <body>;
    __lent
}
```

- Errors in setup propagate with `return Err(e)`. Nothing was lent, so no
  cleanup runs.
- `name = yield v` becomes `__lent = __with(v);` plus a binding of `name` to
  `Outcome::Ok` or `Outcome::Failed`. The cleanup is the code after it, in the
  same Rust scope.
- `return g(a)` becomes `return g(a, __with);` (`(g.0)(a, __with)` when `g`
  is a value), so the lent value passes straight through.

`with f(a) as s: B` lowers, in order, to:

1. `let mut __retN: Option<R> = None;`, where `R` is the enclosing return type
   (`()` inside a lending function).
2. The arguments in temporaries, in source order.
3. `let __rN = f(.., &mut |v_s: T| -> Result<(), crate::__Raised> { B; Ok(()) });`
4. `if let Err(__e) = __rN { <propagate> }`
5. `if let Some(__v) = __retN { return __v }`, in the outer context.
6. `unreachable!()` when flow analysis says the `with` always exits.

Inside the closure, `Gen` saves `targets`, `caught` and `tail` and sets
`targets` to `[None]`. The `Gen.lend_rets` stack turns `return v` into
`{ __retN = Some(v); return Ok(()); }`, and tail calls are off while it is
non-empty. Code: `compiler/src/constructs/lending/`.

### Dependencies

`dependency` forms lower to plain functions, with lending ones going through `lending_decl`. Resolution (`constructs/deps/resolve.rs`) gives every (Router call site, member) a plan: the dependencies it needs in first-need order (`load`'s, then the handler's, depth-first). Each `Router(...)` call gets a number that the checker and codegen match by the call's start position, and codegen stores it in the compiler-filled field `_site`. Handlers are generated per (site, member) and `handle` dispatches on `_site`. A handler decodes the request, then nests the dependency calls and lending closures in plan order, so each closure holds the next and cleanup runs in reverse. Inside the innermost closure the member's guard chain runs (Router's, group's, member's, deduplicated, see `constructs/guards/codegen.rs`) after decode and before `load`, `available=`, `disabled=` and the body; a guard that raises goes to the same failure path, so cleanup gets `Failed`. Dependencies are still all created before the guards run. The response is kept in an outer `Option`, and the borrower returns `Err` when something raised, so cleanup gets `Failed`. App-scoped values are cached in a generated `thread_local!` and created on first use. Code: `compiler/src/constructs/deps/`, `constructs/web/codegen.rs`.

`serve(router, port)` is a stub in `web.ouro` whose body the compiler writes, like `handle`'s: a `match` on `_site` calling a generated `serve_<N>` (`constructs/web/serve.rs`). `serve_<N>` creates the site's app-scoped dependencies in plan order, a lender as a nested closure, and the innermost closure stores each value in the dependency's cell (`set_<name>`, see `dependency_decl` in `constructs/deps/codegen.rs`) and calls `ouro_rt::server::serve`. That binds `127.0.0.1`, installs the SIGINT handler and answers requests one at a time through a handler that builds a `Request` and calls `handle`. When it returns, the closures unwind and cleanup runs in reverse with `Ok`. If a dependency raises during startup, lenders already created get `Failed` and the program traps.

### Arithmetic and traps

- `+`, `-`, `*`, and `**` on `int` call `ouro_rt` helpers that use Rust's
  checked arithmetic and trap on overflow. `//` and `%` use floor-semantics
  helpers that trap on a zero divisor.
- **Every trapping helper receives a static source location** (`&'static
  Loc { file, line, col }`) generated from the Ouro span. A trap prints
  `runtime error: integer overflow at ledger/rules.ouro:14:12` and exits with
  a nonzero status. This satisfies "never point at Rust" for runtime failures,
  not only for compile errors.
- Stack exhaustion is the one runtime failure that cannot report an Ouro
  location for now. The generated `main` runs the program on a thread with
  a large stack, which makes this failure rare. Tail calls never use stack.

### Records and methods

- `record R` becomes `struct R(Rc<RData>)` with `struct RData { fields }`.
  Field access `r.f` becomes `r.0.f.clone()`.
- Construction is only ever generated with named fields, because the checker
  has already matched keyword arguments to fields and filled in defaults.
- Methods and properties become `impl R { fn m(self_: &R, ...) }`.
  `inv.m()` and `Invoice.m(inv)` lower to the same call. For a record that
  wraps a value, `R` is an empty struct and `self_` has the erased base type.
- `replace(r, f=v)` becomes a struct literal that clones every field except
  the replaced ones.
- `implements Eq` adds `impl PartialEq for R` whose `eq` calls the type's
  `eq` method, which the `Eq` derive macro writes. That gives `==`. For
  generic records the impl has `T: PartialEq` bounds, which gives conditional
  equality. Enums do the same.
- A record that implements `Checked` runs its `check` on every build. A
  constructor, wrap or `replace` lowers to
  `{ let t = <build>; <Record>::check(t.clone()).map(move |_| t) }`, passed
  through `Gen::failing` so it propagates like any failing call. Fields filled
  from defaults are checked too. The code is in
  `compiler/src/constructs/records/checked.rs`. `Checked` itself isn't an Ouro
  contract: the resolver intercepts `from checks import Checked` (only from the
  shipped `checks`) and sets the `checked` field of the module's scope, which
  `implements Checked` looks up.
- A constructor or wrap whose explicit arguments are all constants isn't
  raising: the checker pushes it to `typed.const_checks` instead of calling
  `call_raises`, and `checked_value` emits the plain build. After analysis has
  no errors, `check_project` and `compile_project` call
  `const_check_diagnostics`, which runs `generate_probe`: the same program with
  a `main` that evaluates each constant site's checked build and prints
  `i ok` or `i err <message>`. It is built into `<build_dir>-probe`, run with a
  10 second limit, and the output is mapped back to the sites by index. A
  failure becomes an error at the call; a trap or timeout is an error at the
  first site that didn't report. The language server doesn't run it.
- A private field restricts construction, `replace`, and patterns outside its
  file. This is enforced in `resolve`. Codegen does not change.

### Enums and `T | None`

- An Ouro enum becomes a Rust enum with struct-like variants. Recursive payload
  fields are wrapped in `Rc`.
- Enum values (`enum Account(str)`) generate `value()` and
  `from_value(&str) -> Option<Account>` as an `impl` with a `match`.
- `T | None` becomes `Option<T>`. Because the checker flattens optionals,
  codegen never sees `Option<Option<T>>`. An `is None` test becomes
  `.is_none()`, and a narrowed use becomes `.unwrap()`, which the checker has
  proved safe.

### Contracts and implementations

A contract implementation has to be a *value*, so it can be passed to
`diff(rule, ...)` and stored in catalogs. That rules out a Rust trait with
static functions, because those cannot be passed around as values. Instead:

- `contract C[T]` becomes a **struct of function pointers and constants**:

  ```rust
  #[derive(Clone)]
  struct PostingRule<Source> {
      id: Rc<str>,
      lookup_key: fn(&PostingRule<Source>, Source) -> Rc<str>,
      entries: fn(&PostingRule<Source>, Source) -> List<Entry>,
  }
  ```

  Every hook pointer receives the struct itself as its first argument. Only
  default hooks use it, but a uniform signature keeps dispatch simple.
- `module X implements C[Invoice]` becomes free functions
  `X__lookup_key`, `X__entries`, and so on, plus one value:

  ```rust
  fn X() -> PostingRule<Invoice> { PostingRule { id: "...".into(), lookup_key: X__lookup_key, ... } }
  ```

  `X.entries(inv)` called directly lowers to `X__entries(&X(), inv)`. Passing
  `X` as a value lowers to `X()`.
- A **default hook** (one with a body in the contract) becomes a generic
  function `C__hook<T>(this: &C<T>, ...)`. Implementations that do not override
  it use that function's pointer. Inside the default's body,
  `Self.other_hook(args)` lowers to `(this.other_hook)(this, args)`, and
  `Self.id` lowers to `this.id.clone()`. That is how a default reaches the
  current implementation.
- A **contract for types** (a contract with at least one hook that takes
  `self`, such as `Eq`, `Show` and `Json`) is not a value. It becomes a Rust
  trait `k_Name: Sized` with one associated function per hook, and each
  record or enum that implements it gets `impl k_Name for R` forwarding every
  hook to the type's method. A hook without `self` (`from_json`, `decode`) is
  a static function of the trait, called on `Self` or on a bounded type
  parameter: `T.from_json(...)` lowers to `<T as k_Name>::f_from_json(...)`.
  A generic record implements the trait when every type parameter does.
  Records and enums can have methods and implement these contracts; record
  and enum type parameters can't carry bounds.
- A bound on a contract for types (`[T: Json]`) is a Rust trait bound. It
  also adds `Clone`, like the other bounds.
- **Bounds** (`[T: Eq]`) become Rust bounds (`T: PartialEq + Clone`). Every
  generic parameter also gets `Clone`, because generated code clones freely.
- Contract values are never `Eq`. The checker rejects `==` on them, so no
  `PartialEq` is generated.

### `Json`

`Json` is a contract for types in the shipped `json` module
(`contract Json(derive=json_derive)`): `to_json` and `from_json` are derived,
`encode` and `decode` are default hooks. `json_derive` is an Ouro macro in the
`macros` module. From a record's fields it writes `to_json`, and a
`from_json` that decodes each field into a typed local, collects every
problem, then builds `Self(...)`. A wrap decodes its base and runs its
`check`; an enum becomes a `match` over its cases. `from_json` returns the
library enum `Decoded[T]`. `names` (`Names.AsWritten` or `Names.Camel`) is a
keyword-only last parameter, and a call that leaves it out gets
`Names.AsWritten` from the compiler.

`Json` for `int`, `str`, `list[T]`, optionals, dates and the other built-in
types is hand-written in `json.ouro` (`*_to_json`, `*_from_json`).
`constructs/json/link.rs` links them to the contract with a table. `JsonValue`
and `Problems` are Ouro too; `parse` and `render` have bodies the compiler
writes (`constructs/json/value.rs`) over `ouro_rt::json`, which parses (number
text is kept, so `1.0` isn't an `int`) and writes.

A trap in that code (encoding a NaN or infinite float) is reported at the
user's `encode` call: the call is wrapped in `ouro_rt::json::enter` and
`leave`, which set a thread-local caller location.

### `posting` and descriptors (milestone 3)

- **Finding the contract.** For v1 the compiler simply knows that
  `posting` (imported from `ledger`) checks against the `PostingRule` contract
  declared in `ledger`. The contract itself is ordinary Ouro source. This
  hard-coded link goes away when libraries can define their own forms.
- `posting X(Source):` desugars to `module X implements <Contract>[Source]`.
  Hook signatures are taken from the contract, `id` is required, and any
  annotations the author wrote are checked against the contract.
- **One catalog per source type.** `PostingDescriptor[S]` and
  `PostingCatalog[S]` are ordinary Ouro records in the `ledger` platform code:

  ```python
  record PostingDescriptor[S]:
      id: str
      rule: PostingRule[S]

  record PostingCatalog[S]:
      private descriptors: list[PostingDescriptor[S]]
      # build(...) checks for duplicate ids; lookup, iteration, and dispatch are methods
  ```

  `X.descriptor` is a generated top-level value,
  `PostingDescriptor(id=X.id, rule=X)`. No type erasure is needed, because
  every entry in a catalog has the same source type.
- **Duplicate IDs** are detected by the catalog's build function at runtime,
  in ordinary Ouro code. A compile-time diagnostic for a literal list is a later
  analysis pass.
- **App isolation** follows from catalogs being plain values. Two app values
  hold two catalogs, and nothing global is mutated, so the pass condition's
  isolation test has nothing to defeat it.

### Top-level declarations

Immutable top-level bindings, such as `rules = PostingCatalog(...)`, become
lazily initialized statics (`std::sync::LazyLock` or a `thread_local!`
`OnceCell`, because `Rc` is not `Sync`). They are evaluated on first use. An
initializer that refers to itself is rejected by the dependency check in
`resolve`.

## The generated Cargo project

```
<project>/.ouro/build/
  Cargo.toml          # depends on ouro_rt (path dependency to the runtime shipped with the compiler)
  src/main.rs         # mod declarations + main that calls the Ouro entry point
  src/m_ledger_rules.rs
  src/m_domain_invoices.rs
```

- Each Ouro module becomes one Rust module, all in one crate. Visibility is
  already enforced by Ouro, so everything is generated as `pub(crate)`.
- The release profile sets `panic = "abort"` and keeps overflow checks off,
  because the runtime helpers check overflow explicitly with locations.
- The build directory is reused between runs, so Cargo's own incremental cache
  makes rebuilds fast.
- If `cargo build` fails, the compiler reports an internal compiler error with
  the rustc output attached, and never shows that output as a user
  diagnostic.

## CLI

| Command | Behavior |
|---|---|
| `ouro run <dir\|file>` | compile, build, and run; forward the exit code |
| `ouro build <dir\|file> [-o out]` | compile and build a binary |
| `ouro check <dir\|file>` | stop after analysis; print diagnostics and warnings |
| `ouro fmt <dir\|file>` | format in place, with no options; `--check` only reports |
| `ouro lsp` | language server over stdio: diagnostics, formatting, hover, go-to-definition |
| `ouro emit <dir\|file>` | print the generated Rust (for compiler debugging) |

## Testing strategy

- **Unit tests per stage:** lexer token streams, parser AST snapshots, checker
  cases, and exhaustiveness cases.
- **Fixtures** exercise the real entry point, as `v0.md` and `v1.md` require:
  - `tests/fixtures/<construct>/pass/name.ouro` is built and run, and its
    stdout is compared against `name.stdout`;
  - `tests/fixtures/<construct>/fail/name.ouro` is checked, and its rendered diagnostics
    are compared against `name.stderr`. That includes file, line, column, and
    message, so diagnostic regressions are caught.
- Every fixture is also run through the formatter: the output must be
  unchanged by a second run (idempotence), and every comment must survive.
- **Parser parity:** every passing fixture must parse with the tree-sitter
  grammar with no error nodes. This keeps the editor grammar in step with the
  compiler without generating one from the other.
- Every pass condition in `v0.md` and `v1.md` maps to at least one named
  fixture.

## Milestones 4–6 (sketch)

- **Milestone 4, ledger demo:** pure Ouro, as the decisions log proposes. The
  ledger is a record holding a `list[PostedEntry]`. `diff` returns an
  adjustment value, and committing it returns a new ledger. This needs no new
  compiler features beyond milestone 3. `Date` comes from the standard library
  with checked construction and `Eq`. The closed-period policy compares dates,
  so it will also need `Ord` (see below).
- **Milestone 5, actions:** `action` lowers like `posting`: a typed function
  plus a generated adapter `fn(&Json) -> Result<Json, DispatchError>`. Codecs
  are generated from record and enum definitions into `ouro_rt` JSON values.
  The HTTP endpoint and JSON live in the runtime and stdlib, but their Ouro
  surface is an open question in `decisions.md`.
- **Milestone 6, async:** `async def` lowers to a Rust `async fn`, and `await`
  to `.await`. The runtime drives it on a single-threaded executor, which
  keeps `Rc` valid. Multicore support would force `Rc` to become `Arc`. That
  is a codegen-wide change, but the language surface does not change.

## Needs decision (collected)

The questions this document raised earlier are resolved in `decisions.md`.
These are the ones that remain:

1. **`Date` ordering.** Milestone 4's closed-period policy needs `Ord` on
   `Date`.
2. **What happens when a catalog is built with a duplicate rule ID:** settled:
   the builder raises `DuplicateRuleId`, which the caller handles.
