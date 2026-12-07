# Design Decisions

The running log of language decisions, alongside `design.md` (vision),
`v0.md` and `v1.md` (milestones), and `architecture.md` (compiler internals).
Keyword names are still placeholders.

Each section separates **Decided** (explicitly agreed) from **Proposed**
(recommended and not objected to, but not yet confirmed). Promote or revise
proposed items as they come up.

**Scope terms.** **v0** (`v0.md`) is a small language with the full tooling
loop. **v1** (`v1.md`) adds the ledger and actions on top of it. Items marked
"later" are candidates for a release after v1. "For now" means "for v0 and v1,
open to revisiting later".

## Core principle

**Decided**

- **Strong static type checking, with almost no runtime failures.** If an
  operation can fail, the type system should say so (`T | None`, `raises`), or
  the compiler should reject the program. Prefer designs that fail at compile
  time over ones that assume success and throw at runtime. For example,
  universal structural equality was ruled out because it crashes at runtime on
  values that cannot be compared.
- **When a runtime error is acceptable:** when the program is correct as
  written, but the data has gone outside the bounds it was designed for. The
  program must not keep running with a wrong answer. The accepted runtime
  failures are integer overflow, stack exhaustion, running out of memory, and,
  for now, integer division by zero.

## A small compiler; the rest is Ouro

Agreed 2026-12-06. This replaces the compiler-known forms of JC-031 and the
sections built on it (`posting`, web forms, ORM, dependencies, guards), which
are now migration targets rather than the design. Sources looked at: Mojo's
stdlib (`Bool`, `Writable`, `Equatable`), Nim, Elixir and Ecto, Racket and
Clojure, Rust proc macros, serde, axum.

**Decided**

- **A feature belongs in an Ouro library unless there is a strong reason it
  can't be written in Ouro.** The model is Mojo, where `Bool`, `Int` and
  `String` are library structs over low-level primitives, and Haskell and
  Racket, where most of the language is library code.
- **Declaration keywords are macros**, defined in Ouro libraries and imported
  like anything else. "Form" is retired as a term. `posting`, `action`,
  `router`, `model`, `dependency` and the rest become library macros. `group`
  is retired (see Actions and routers below). `handle` and `serve` become
  plain Ouro.
- **A macro takes syntax and returns syntax** (Nim, Elixir, Rust, Lisp). It
  runs at compile time and receives whatever the fixed grammar parsed after
  its name. The compiler has no declaration shapes and no type questions for
  macros. A macro accepts shapes by matching on quoted patterns with the
  ordinary `match` (Racket's `syntax-parse`, Elixir), and rejects others with
  `error(node, "...")`, which points at the user's code. It builds code with
  `quote:` and `{...}` holes (`{..xs}` splices a list). Quotes are hygienic: a
  name a quote introduces never clashes with the user's. Helpers like `.params`
  and `.fields` are Ouro library code over the syntax tree, like Rust's `syn`.
- **Type questions go to the type checker on the generated code** (serde,
  axum). A macro doesn't check that a field is `Json`; the generated call fails
  to type-check and the error maps back to the field.
- **A macro can read the code of another named declaration** (Nim's
  `getImpl`), for example the guard functions in `guards=[auth.signed_in]` or
  the providers in `dependencies=[...]`.
- **Dependencies keep their layers, and are matched by name, Litestar style**
  (2026-12-06). A parameter gets the dependency with the same name:
  `dependency user(...) -> User` fills `user: User`. The router macro looks up
  names closest layer first, and reports a missing name, or a parameter whose
  type isn't the provider's return type, at compile time. That compile-time
  check answers the reason `serve.md` gave for rejecting Litestar's string
  keys. It replaces matching by type (OURO-32), so the users router can take
  both `target: User` (the object) and `user: User` (the signed-in user).
- **Deriving is a macro on top of a contract** (serde; changed 2026-12-07).
  This replaces "deriving is not a macro" (default hooks unrolled with
  `fields(Self)`). Mojo, Zig and Nim build a decoded value by assigning its
  fields one at a time. Ouro has no mutation, so `decode` couldn't be written
  as a default hook. A macro can write out `Self(a=..., b=...)` in full.
  - A contract names its derive macro: `contract Json(derive=json_derive):`.
    `record X implements Json` is unchanged. When a record implements a
    contract that names a derive, the compiler calls the macro with
    `use.on = X`, splices the `def`s it returns into the record as methods,
    then checks `implements` as for any contract.
  - The contract stays a type-system fact (bounds, dispatch). Only the code
    for each type comes from the macro. Hooks that don't read fields are
    ordinary default hooks, written once.
  - A hook written by hand overrides the derived one: `definition(X).methods`
    lists those already written, and the macro skips them.
  - A field whose type doesn't implement the contract fails to type-check in
    the generated call (`Email.problems(...)`), and the error maps back to the
    field.
  - Enums use the same macro, which reads the variants from `definition(...)`
    and generates `match` arms. Nothing new is needed in the compiler.
  - `Json`, `Eq` and `Show` all work this way. `Eq` keeps its compiler links
    to `==`, `in` and bounds, which belong to the contract, not the derive.
    There is no `Hash` until Ouro has dicts or sets (2026-12-07).
  - `Json` has two derived hooks and two written once:

    ```python
    contract Json(derive=json_derive):
        def to_json(self, names: Names) -> JsonValue
        def from_json(value: JsonValue, path: str, names: Names) -> Decoded[Self]

        def encode(self, names: Names) -> str:
            return render(self.to_json(names))

        def decode(text: str, names: Names) -> Self raises ValidationError:
            decoded: Decoded[Self] = Self.from_json(parse(text), "", names)
            match decoded:
                case Value(value):
                    return value
                case Failed(found):
                    raise ValidationError(problems=found.items)
    ```

    The derived `from_json` decodes each field into a local whose type is
    written in a type position, and the field's decoder is found by inference
    from that type, so no type is written where an expression goes (no
    `list[Tag].from_json(...)`):

    ```python
    def from_json(value: JsonValue, path: str, names: Names) -> Decoded[Self]:
        obj = value.as_object()
        if obj is None:
            return Decoded.Failed(problems_at(path, "expected an object"))
        handle: Decoded[Handle] = field(obj, "handle", path, names)
        tags: Decoded[list[Tag]] = field_or(obj, "tags", path, names, [])
        ...
        return Decoded.Value(Self(handle=handle.value, tags=tags.value))
    ```

    `field[T: Json]` and `field_or` are generic std functions that call
    `T.from_json`. Every problem is collected before failing, and nothing is
    mutated. A field's check (`Checked`) runs once its field has decoded, and
    the record's own check after construction. Wire names
    (`names=Names.Camel`) are a parameter of every hook. `Json` for `int`,
    `str`, `list[T]` and the other built-in types is written by hand in std;
    until step 4 makes them library records, the compiler provides those
    implementations.
  - This needs: hooks without `self`, called on `Self` or a type parameter
    (`T.from_json(...)`), never on a written-out type; holes that stand for a
    type (`{f.type}`, in type positions); `quote` as an expression; and
    `definition(...).methods`.
  - Contracts for types are bounds (`T: Json`), not values (`list[Json]` stays
    out), and a generic record implements one when its type arguments do
    (`list[T]` is `Json` when `T` is), checked per concrete type (2026-12-07).
  - The `fields(Self)` unrolling and `type_name(Self)` from step 1 are removed
    once `Show` moves to a derive macro.
- **Primitive types are library records over Rust, Mojo style.** For example,
  `record bool(rust.bool)` and `record int(rust.i64)`, with operator methods
  whose bodies call the runtime crate. A one-field record compiles to the bare
  Rust value. Not Haskell style: `bool` is not an `enum`.
- **What stays in the compiler**, each with its reason:
  - lexer, parser and the fixed grammar;
  - the type system: records, enums, contracts, generics, unions and `None`,
    functions and lambdas, `raises`, `lends`;
  - control flow (`if`, `while`, `for`, `match`, `try`, `return`), tied to
    library contracts: `for` uses `Iterable`, and `if` needs `bool`;
  - syntax tied to contracts: operators, indexing, literals, f-strings;
  - a short list of known names (`bool`, `int`, `str`, `list`, `Iterable`, ...)
    so the compiler knows which library type a literal or a condition has, but
    not how it works;
  - compile-time evaluation: macros, `quote`, reading another declaration's
    code, compile-time lists, and calling a contract's derive macro;
  - the Rust escape hatch;
  - generating Rust, the build driver, diagnostics and the language server.
- **Compile-time lists** (Nim's compile-time variables). A macro can append
  to a list that a value declares, and code that reads the list sees its final
  contents for the program, so declaration order doesn't matter. `action ...
  on post_actions` uses this to add itself to its group.
- **Actions and routers** (agreed 2026-12-06; full design in `web-forms.md`):
  - An action is a declaration with a body of settings and hooks, as designed
    on 2026-12-02 from Phil's Python framework:
    `action delete on post_actions:` with `label`, `icon`, `confirm`,
    `priority` and `tool`, and the hooks `available`, `disabled` and `run`.
    Every hook takes the object and what else it needs as parameters.
  - `run` returns `ActionExecutionResponse` (message, `created_id`,
    `invalidate`), as in Phil's Python.
  - The header says what is being added and to what: `action <name> on
    <group>:`. It has no parentheses, so it doesn't read as a function.
  - An action names its group, not the model type, so every link can be
    followed by name (action, group, router), and a model can have several
    groups (public and internal, as in Phil's Python).
  - `post_actions = ActionGroup(model=Post, load=dao.get_post)` is a plain
    value. It has no path.
  - A router is plain HTTP. It knows paths, routes, guards and dependencies,
    and nothing about actions. It takes `routes: list[Route]`, and the group
    hands over its routes explicitly:
    `router posts(path="/posts", routes=[get_post, *post_actions.routes], ...)`.
    A router exposes its own `.routes`, already prefixed, so nesting is
    `router app(routes=[*posts.routes, *users.routes])`.
  - `*xs` inside a list literal is new syntax (today `*rest` is only a
    pattern).
  - `detail <name>:` and `listing <name>:` have the same shape as actions: a
    body of settings and a `run` hook. They are plain routes for the router's
    `routes=[...]`, at `GET /{id}` and `POST /lists/<name>`. Both take
    `actions = post_actions` to report each action's state for the object or
    row. `group` and its single unnamed detail and list are gone.
- **`and`, `or` and `elif` are macros** in the prelude (Racket). `a and b`
  expands to `b if a else False`, `a or b` to `True if a else b`, and `elif`
  to a nested `if`. The parser still knows them as keywords with their
  precedence. `x if c else y` stays core, because `and` and `or` expand to it.
  Errors name the macro (`and` needs a `bool`), and narrowing works through
  the expansion.
- **Macros run as compiled programs; the shipped ones are prebuilt**
  (2026-12-06). A macro library is compiled to Rust and run like any program,
  as Rust, Swift, Scala 3 and Elixir do, and as the compiler already does for
  its `Checked` probe (`driver/build/probe.rs`). Macros shipped with Ouro
  (`action`, `router`, `model`, `dependency`, `and`, `or`, ...) are compiled
  once when the compiler is built and linked into it, so ordinary programs pay
  no build step. Consequences:
  - Macros run the same generated Rust as programs, `rust_call` included, so
    there's no second implementation of Ouro. An interpreter (Zig, Nim) was
    rejected: it couldn't run `rust_call` without copying the runtime, and
    Phil called it "hard" on 2026-12-05.
  - A macro can't be used in the module that defines it (Rust, Scala and
    Elixir have the same rule).
  - Changing a user macro library rebuilds it (about a second; unchanged
    builds are cached). The language server runs the built macros, as
    rust-analyzer does.
  - A macro that runs too long is stopped with a time limit, as the probe is.
- **ORM query translation is a library too.** A macro called like a function
  gets its arguments as syntax, so `where(Post.x == v)` can turn the
  expression into SQL (like C#'s LINQ).
- **Order of work.**
  1. The base: running macros (compiled, std ones prebuilt), `quote`,
     compile-time lists and `fields(T)`. Done when `and`, `or` and `elif`
     are prelude macros, a user macro in a test library works, and `Eq` or
     `Show` is derived with `fields(Self)`.
     **Done** (squash-merged 2026-12-07).
  2. `Json` and the other derives, then the web, ORM and dependency macros.
     Proposed split, with a review between the parts:
     - **2a, derives:** `Json`, `Eq` and `Show` as derive macros on their
       contracts (see "Deriving is a macro on top of a contract"). Starts
       with two items held back from step 1: narrowing on an attribute
       (`if rec.fields is None:`) and holes that stand for a type
       (`list[{t}]`). Then hooks without `self`, contracts for types as
       bounds, `quote` as an expression, `definition(...).methods` and
       `contract X(derive=m)`.
       **Done** (2026-12-07; calls made are listed under "Calls made while
       building 2a").
     - **2b, web, ORM and dependencies:** first the Rust escape hatch
       (`rust.T` and `rust_call`, see below), with the SQLite and HTTP glue
       the compiler writes today moved into the runtime crate behind named
       functions, so the libraries are plain Ouro from the start (moved here
       from step 4, 2026-12-07). Then `action`, `ActionGroup`, `detail`,
       `listing`, `router` (with `*xs` in list literals), `model`, `where` as
       an expression macro (library macros inside expressions), and
       `dependency` matched by name. Then delete the compiler-known web, ORM,
       deps and guards code and rewrite chirp. The ORM's check for reading
       a relationship that wasn't loaded (OURO-26) and the per-endpoint error
       lists on hover (OURO-33) are dropped, not ported (2026-12-07): reading
       an unloaded relationship becomes a runtime error.
  3. `posting`.
  4. The primitive types (`bool`, `int`, `float`, `str`, `list`, dates,
     regex) move into std Ouro over the escape hatch from 2b. This is the
     largest move.
- **Step 1 in detail** (2026-12-06):
  - A new `expand` stage runs after modules and before resolve. It runs each
    macro, splices its result, and repeats until no macro uses are left.
  - One use-site grammar for every macro: `<macro> <name> [on <expr>]
    [(<params and settings>)] [-> <type> [lends] [raises ...]] [: <block>]`,
    where the block is ordinary statements. Two words at the start of a line
    mark a macro use, so the parser doesn't need to know which words are
    macros.
  - Syntax goes between the compiler and a macro as one general node type,
    as in Nim and Elixir: `record Syntax` with a kind, text, children and
    span. Authors don't read it by position: they get typed views of it
    (see "Writing macros is easy" below), which are library code.
  - `quote:` with `{x}` and `{..xs}` holes (braces are free: Ouro rejects them
    outside f-strings). Quoted names are renamed so they can't clash. User
    nodes keep their spans; a library macro's quoted nodes point at its
    code, with a second label at the use. Matching on quoted patterns comes
    later.
  - A user macro library is compiled to a Rust program that reads requests and
    writes syntax as JSON, one process per compile, cached by content hash and
    time-limited like the probe. Shipped macros have their generated Rust
    checked in, regenerated by `just builtins` with a staleness test (as
    `parser.c` is), and are linked into the compiler.
  - `definition(name)` gives the syntax of a declaration in an imported
    module, after its own expansion. A cycle is an error.
  - A compile-time list is a record field with the default `collected()`, for
    example `actions: list[Action] = collected()` on `ActionGroup`. Macros add
    items to a named value's field (`action ... on post_actions`), and the
    compiler fills the field on that value's construction in module order,
    then source order.
  - `for f in fields(Self)` is allowed only in a contract's default hook, and
    is unrolled per implementing type before codegen (Ouro generics become
    Rust generics, so Rust can't do it). `f.name` is a `str`; `f.get(self)`
    has the field's type.
  - **Contracts for types** (agreed 2026-12-06, kept minimal). Contract hooks
    couldn't take `self`, and `record X implements ...` only took the
    compiler-known `Eq`, `Checked` and `Json`, so `fields(Self)` had no
    contract to live in. Now:
    - A contract whose hooks take `self` is a contract for types, and only
      records implement it. Its hooks all take `self`, and it has no
      constants.
    - `Self` means the implementor: the module in a contract for modules, the
      type in a contract for types.
    - A record method with a hook's name overrides the default, and must have
      the hook's signature. A required hook with no method is an error.
    - It is called as a method: `p.show()`.
    - It is not yet a bound (`T: Show`) or a value (`list[Show]`).
    - The one-contract limit doesn't apply to these:
      `record P implements Eq, Show:`.
  - **Step 1 derives a new `Show`, not `Eq`** (2026-12-06). `Eq` is tied into
    `==`, `in`, conditional generic equality and `T: Eq` bounds, so moving it
    belongs with the other derives in step 2. `Show` is a prelude contract
    with one default hook, `def show(self) -> str`.
  - **A macro is defined with `macro`** (2026-12-06):
    `macro shout(use: Use) -> Syntax:`. It takes one parameter, the whole
    use, and returns syntax, or `None`. `error(node, "...")` returns an error
    node, which the compiler reports at `node`.
  - **`elif` reaches its macro as a use** (2026-12-06): each `elif` and what
    follows it is handed to the `elif` macro, which returns a nested `if`.
  - **The ORM's `where(a and b)`** (2026-12-06): until step 2 moves the ORM
    to a library, `orm/sql.rs` reads the expanded `b if a else False` (and
    `True if a else b`) as `AND` (and `OR`).
  - **Macros add to a compile-time list with `collect(target, item)`**
    (2026-12-06). It fills the one `collected()` field of the target's record
    (more than one such field is an error). Items resolve in the module that
    contributed them, even though they are spliced into the value's
    construction in an earlier module.
  - **Calls made while building step 1** (2026-12-06, need Phil's review):
    - Ouro has no `for` statement and no mutation, so an unrolled
      `for f in fields(Self):` statement couldn't build anything. `fields(Self)`
      is unrolled in a comprehension instead:
      `[f"{f.name}={f.get(self)}" for f in fields(Self)]` becomes a list
      literal with one element per field.
    - `type_name(Self)` is the implementing type's name as a `str`, also only
      in a contract-for-types default hook, so `Show` can print
      `Point(x=1, y=2)`.
    - `error`, `definition` and `collect` come from the shipped `macros`
      module (`from macros import error`), not the prelude. Prelude names
      can't be rebound anywhere, and `error` is a common local name.
  - **Writing macros is easy** (2026-12-06, Phil's review of step 1). The
    bar is that a macro reads like this:

    ```python
    macro field_names(use: Use) -> Syntax:
        rec = definition(use.on)
        fields = rec.fields
        if fields is None:
            return error(use.on, "`field_names` needs a record")
        return quote:
            def {use.name}() -> list[str]:
                return [{..[f.name for f in fields]}]

    macro route(use: Use) -> None:
        collect(use.on, "/" + use.name)
    ```

    - A macro gets the use as a typed `Use`: `name`, `on`, `params`,
      `settings`, `functions`, `returns`, `body`, with `use.setting("x")`
      and `use.function("run")`. `definition(x)` gives a `Definition`
      (`fields` for a record, each with `name`, `type`, `default`). No
      positional indices in code a macro author writes.
    - Holes take plain values, and the hole's place decides what they
      become: a `str` is a name where a name goes and a string literal
      elsewhere; `int` and `bool` are literals; `Syntax` and the views are
      spliced as code. `{..xs}` spreads a list of any of these. `collect`
      takes the same.
    - A macro can return `None` to add no code.
    - `Syntax.kind` is the enum `Kind`, not a string.
    - Hygiene works both ways, as in Racket and Elixir: names a quote binds
      don't clash with the user's, and names a quote uses but doesn't bind
      resolve where the macro was written. A `web` macro emitting
      `Route(...)` works without the user importing `Route`.
    - Hygiene renames only what a quote binds as locals (and the `def`s and
      values at its top). Parameters and methods of declarations a quote
      makes keep their names, since callers pass them by name.
    - `print` in a macro goes to stderr while the macro library serves the
      compiler, whose protocol is on stdout.
    - The language server doesn't wait for a macro library to build: it
      builds it in the background, and the uses stay unexpanded until it is
      done. A new build removes the library's older builds.
    - `quote` is a name, not a quote, in a header that ends with `:` (an
      `if` or `elif` condition, a `match` subject, a guard), so
      `if price > quote:` works.
  - **Calls made in that rework** (2026-12-06, need Phil's review):
    - `Syntax`, the views and `Kind` live in the shipped `macros` module, not
      the prelude: prelude names can't be rebound anywhere, and `Use`,
      `Param`, `Field` and `Setting` would block common user names. `and`,
      `or` and `elif` moved there too, and still need no import.
    - `Use` also has `args` (the operands of `and`/`or`, the condition of
      `elif`) and `rest` (what follows an `elif`), so the operator and
      clause macros take a `Use` like the others. The node gained two slots
      for them.
    - `use_of(node) -> Use` is public in the `macros` module: a macro
      library's generated `expand` calls it.
    - Settings come from both `x=e` in a use's parentheses and `x = e` lines
      in its block; `params` holds only the parameters without a default.
    - A use's block can hold `def`s: they are `use.functions`, not
      statements in `use.body`.
    - Holes can't yet stand for a type (`list[{t}]`); they can for the
      names of `def`, `record`, `enum`, `type` and `contract`.
  - **Calls made while building 2a** (2026-12-07, need Phil's review):
    - Unions are only `T | None`, so `from_json` returns the library enum
      `Decoded[T]` (`Value(T)`, `Failed(Problems)`), not `Self | Problems`.
      `Problems.at` and `join` are the free functions `problems_at` and
      `join_problems`: a plain record can't have static methods.
    - A contract is a contract for types when at least one hook takes `self`.
    - A generic record implements a contract for types when every type
      parameter does. Record and enum type parameters can't carry bounds.
    - `==` on a type that implements `Eq` goes through a Rust `PartialEq`
      impl that calls `eq`. `T: Eq` bounds still lower to `PartialEq`.
    - Enums can carry methods and implement contracts for types.
    - Shipped derives run from the prebuilt built-ins, the prelude's
      included. A derived top-level `def` keeps its name.
    - `names` is a keyword-only last parameter of `encode`, `decode` and the
      hooks. Contract hooks have no parameter defaults, so the compiler fills
      in `Names.AsWritten` when a call leaves it out.
    - `Json` for the built-in types is written by hand in `json.ouro` and
      linked by a table in `constructs/json/link.rs`, until step 4.
    - A trap in library JSON code reports the user's call site, through a
      thread-local caller location. The hidden location parameter replaces it
      when `rust_call` arrives.
    - Errors inside derived code are dropped when the program has an error
      of its own.
    - A `Checked` wrapper nested as a generic argument (`Page[Handle]`) isn't
      checked on decode.

- **The Rust escape hatch is only `rust.T` types and `rust_call("path", ...)`**
  into the runtime crate (agreed 2026-12-07). There is no inline Rust text,
  and only shipped std libraries may use it for now. The runtime crate becomes
  the Rust half of std.
  - A Rust type is `rust.<Name>[T, ...]`, limited to names the runtime crate
    re-exports: `record list[T](rust.Vec[T])`.
  - `rust_call("module::fn", args...)` takes its result type from the
    declared return type of the Ouro function that calls it.
- **Operators and `for` reach library types through contracts** (agreed
  2026-12-07). One contract per operator family, with plain method names:
  `Add`, `Sub`, `Mul`, `Div`, `Neg`, `Ord`, `Eq` and `Index`, for example
  `def add(self, other: Self) -> Self`. `Iterable[T]` is
  `def items(self) -> rust.Iter[T]`, an iterator from the runtime, so `for`
  and comprehensions compile as they do today.

**Proposed**

- **`tuple` may stay compiler-known** until generics can take any number of
  type parameters.


## Identity

**Decided**

- The language is **Ouro**, with the file extension `.ouro`.
- Ouro is its own language. Rust is an invisible backend, and users never see,
  name, or call Rust. Rust interop and embedding are explicitly out of scope.
- There is no host program. HTTP, JSON, I/O, and executors come from Ouro's own
  runtime and standard library. Those are implemented in Rust internally but
  exposed only as Ouro modules.
- The compiler is written in Rust. It has its own indentation-aware lexer and
  parser, so the syntax is free to diverge from Python's grammar.
- The compiler emits a Cargo project and builds it. This is an internal detail,
  and there is no user-facing package model yet.
- Source locations are kept through every compiler stage. Diagnostics always
  point at Ouro source, never at generated Rust.

## Paradigm

**Decided**

- Ouro is functional in the ML/OCaml style. Ouro values are immutable, and
  bindings cannot be reassigned. Effects such as `print` are allowed anywhere
  for now.
- Things that change over time are modeled by passing new values forward. For
  example, applying a posting returns an updated ledger value, and the app
  explicitly passes that value into the next operation.
- Functions are declared with `def`.
- Functions use an explicit `return`. A function's value is never its last
  expression.
- **Return rules:**
  - Every path through a function that returns a value must reach a `return`.
  - A `-> None` function may reach the end of its body, or use a bare `return`.
  - Code after a statement that always returns, such as a `match` in which
    every arm returns, is an unreachable-code error.
- There are no mutable variables, no `while`, and no `for` statement. Iteration
  is recursion plus list comprehensions.
- A self call in return position (`return f(...)`) is a tail call and compiles
  to a loop.
- **No shadowing, for now.** Binding a name that is already visible is a
  compile error. Visible names include locals, parameters, imports, top-level
  names, and built-ins. Sibling branches (`if`/`else` arms, `case` arms) may
  each bind the same name.
- **Explicit discard.** A call whose result is not `None` cannot be used
  silently as a statement. Write `_ = f()` to discard the result. This matters
  most for a call that can raise, where a dropped value hides what failed.

**Proposed**

- `if`/`elif`/`else` and `match` are statements. Conditional values use
  `a if cond else b`.
- Only calls can stand alone as statements. A bare `x + 1` is an error.
- Names bound inside a block do not escape it, unlike Python.
- There is no truthiness: conditions must be `bool`.
- Unsupported Python keywords are reserved and give guiding errors. For
  example, `while` points to recursion, and `+=` explains that bindings are
  immutable.

## Types

**Decided**

- Built-in types use lowercase names, as in Python: `int`, `float`, `bool`,
  `str`, `None`, `list[T]`, and `tuple[A, B]`. The capitalization rule (see
  Enums, ADTs, and patterns) applies to user-defined types and variants.
- `T | None` is the built-in optional type:
  - It is the only union form for now.
  - It is part of the language, not an enum with a `None` variant. There is no
    `Some(x)`.
  - `None` is a value. It is also what `-> None` functions return.
  - Optionals flatten: `(T | None) | None` is `T | None`, including when a
    generic `T` is itself optional. A function that must tell "nothing there"
    apart from "a value that is `None`" returns a variant such as
    `Empty | Found(value: T)`, where `Found(None)` carries exactly that
    information. Use this example to test the design.
  - `x is None` and `x is not None` test for absence and narrow the type.
- **Narrowing** applies to locals and stored fields, which are all immutable:
  - It survives an early return, so after `if x is None: return ...`, `x` has
    type `T` for the rest of the block.
  - Computed properties are never narrowed, because they are recomputed on
    every access. To narrow one, bind its result to a local first.
- A field of type `T | None` must still be supplied at construction unless it
  declares a default. When an API needs to distinguish omitted, cleared, and
  set, use an explicit three-case variant.
- Generics in milestone 2: `list[T]`, `T | None`, and whatever contracts need,
  in Python 3.12 style (`def diff[Source](...)`, `contract PostingRule[Source]`).
- Generic inference preserves distinct types. A function that requires two
  arguments of the same `T` rejects an `InvoiceId` paired with an `OrderId`.
- Function parameters and return types are annotated, and local types are
  inferred. The exception is hooks inside a `posting` declaration: their
  signatures are inferred from the contract, and annotations are optional but
  must match the contract when written.
- An empty list literal needs a type from its context. Without one, the
  compiler asks for an annotation.
- Function values and lambdas: see [Functions as values](#functions-as-values)
  (decided 2026-12-01, replacing "wait until an example needs them").

**Proposed**

- `int` is 64-bit. `float` is a 64-bit IEEE float.

## Lists and tuples

**Decided**

- Milestone 2 adds list comprehensions with `if` filters and multiple `for`
  clauses, `len`, and `sum`.
- `+` concatenates lists.
- `match` supports list patterns: `case []:` and `case [first, *rest]:`.
- `sum` works on `list[int]` and `list[float]`. Summing an empty `list[int]`
  gives `0`, and an empty `list[float]` gives `0.0`. The element type must be
  known.
- `tuple[A, B]` is a fixed-arity positional value. Only the tuple behavior the
  examples use is specified: construction `(a, b)`, tuple patterns, and `Eq`
  when every element type is `Eq`.

## Numbers and failure cases

**Decided**

- `int` is a fast 64-bit integer. Arbitrary-precision integers are an opt-in
  standard-library type (`BigInt`) that supports the same operators, with
  explicit conversion between the two.
- `int` overflow traps at runtime, and it never wraps silently. The standard
  library adds `checked_*` functions that return `int | None`, and explicitly
  named wrapping functions for hashing and checksums.
- Integer `//` and `%` by zero trap for now, and `checked_div` returns
  `int | None`. This is a pragmatic exception: a zero divisor usually comes
  from data, so it does not really pass the bounds test. Revisit typed options
  later, such as literal-aware typing or a `NonZero[int]` divisor.

**Proposed**

- There is no implicit mixing of `int` and `float`; convert with `float(x)` or
  `int(x)`.
- `/` is float-only and `//` is int-only. `//` and `%` follow Python's floor
  semantics.
- Data-dependent lookups return `T | None`: `xs[i]`, `d[k]`, `max`, `min`,
  `first` on lists that may be empty, and parsing such as `int("...")`.
- `int ** negative` traps, because it is a bug rather than a data case.

## Dates

**Decided**

- `Date` is a standard-library calendar date with a checked construction path
  and equality.
- Time zones (IANA names) and fractional seconds wait until an example needs
  them.

**Decided** (2026-12-05)

- `DateTime` is a moment that always carries a fixed UTC offset. It stores
  whole seconds since 1970 UTC and the offset in minutes, within ±24h
  exclusive.
- It is built with `DateTime.of(year, month, day, hour, minute, second,
  offset_minutes)`, which returns `DateTime | None`, so the offset is required.
- `==` and ordering compare the moment only, as Python's aware datetimes do.
- It prints as ISO 8601 with `Z` or `±HH:MM`.
- No IANA zone names, no fractional seconds, no fields yet.

**Decided** (2026-12-06, OURO-21)

- `now() -> DateTime` is a built-in. It gives the current time in UTC (offset
  0), takes no arguments, and has no time zone or local-time option.

## Aliases and distinct types

**Decided**

- `type X = ...` is a transparent alias, following Python 3.12. For example,
  `type LookupKey = tuple[str, str]` is just a shorter name for the tuple
  type.
- A distinct type is a record that wraps one value: `record InvoiceId(str)`
  (decided 2026-12-05: "a newtype is just a record"; see
  [Records](#records)). Different kinds of ID are different types, and an
  `OrderId` is never accepted where an `InvoiceId` (or a `str`) is expected.
- **Conversion is explicit.** An `InvoiceId` never silently becomes a `str`. You
  construct one explicitly, as in `InvoiceId("inv-1")`, and unwrap it
  explicitly at the boundary that needs a string.
- Hierarchies of distinct types (for example, an `ObjectId` that both
  `InvoiceId` and `OrderId` belong to) are deferred.

**Decided** (2026-12-05)

- Unwrapping is spelled `id.value`.
- A distinct type has the same runtime representation as its base type and
  inherits its `Eq`, ordering and `Hash`.

## Effects

**Decided**

- Effects (I/O, clock, randomness, network) are untracked in v0 and v1: any
  function can perform them, as in Python and OCaml.
- Revisit after v1. One option is to pass I/O in as parameters, which
  would let the language enforce constraints such as "posting rules cannot
  query the database".

## Equality, ordering, hashing

**Decided**

- `Eq` is a built-in contract that promises an equivalence relation, and `==`
  requires it. Comparing values that are not `Eq`, such as contract
  implementations or function values, is a compile error, never a runtime
  crash.
- Records and enums opt in: `record Invoice implements Eq:`. The compiler
  generates field-by-field equality and reports any field that is not `Eq` at
  the declaration. A record that wraps one value (`record Cents(int)`) is
  `Eq` exactly when its base is, with no `implements Eq` needed.
- Equality is conditional for generics: `Page[T]` is `Eq` when `T` is.
- Generic code states the requirement as a bound:
  `def contains[T: Eq](xs: list[T], x: T) -> bool`.
- `Ord` and `Hash` build on `Eq`.
- **`T: Ord` bound.** `def biggest[T: Ord](a: T, b: T) -> T` accepts a type
  argument that is `int`, `float`, `str`, `Date` or `DateTime`. In the body a
  `T` may be compared with `<`, `<=`, `>` and `>=` (against another `T`), and
  printed, converted with `str()` or used in an f-string. `==` is not allowed:
  `Ord` does not imply `Eq` here, and a parameter has one bound, so `Eq` and
  `Ord` can't be combined. A record that wraps a value is rejected with a note
  to pass `.value`. Other records, enums, tuples and lists are rejected with
  "only int, float, str, Date and DateTime are `Ord`". (Sort keys are wider; see
  Ordered types.)
- Built-in types:
  - `int`, `str`, `bool`, and `None` are `Eq`.
  - `list[T]`, `T | None`, and tuples are `Eq` when their element or payload
    types are.
- **`float` is not `Eq` for now,** because `NaN != NaN` breaks the
  equivalence-relation promise. Whether floats support ordinary `==`, and
  whether Ouro needs a float type with total equality, are separate open
  questions.

## Calls and construction

**Decided**

- Function calls follow Python's rules: positional and keyword arguments.
- Record constructors and record patterns require named fields (see Records),
  except a record that wraps one value, which is built positionally:
  `InvoiceId("inv-1")`.
- Variant payloads follow Python's call rules, positional or named, in both
  construction and patterns: `Move(dx, dy)`, `Shape.Rect(width=2.0, height=3.0)`,
  `case Rect(w, h):`.
- **The dot call:**
  - A record method receives the record as `self`: `inv.total()` and
    `Invoice.total(inv)` are the same call.
  - A hook called on a module or a contract value receives no receiver:
    `InvoiceRecognition.entries(invoice)` and `rule.entries(invoice)`.

## Functions as values

**Decided** (2026-12-01, OURO-7; replaces JC-016 option 1)

Examples kept needing this: sorting records by a field (`grades`, `report`,
`todo`, both cold-start tests), and folds written as `[x, *rest]` recursion.

- **Functions are values.** Any `def` (top-level, method, or lambda) can be
  bound, passed and returned. A function's type is `fn(A, B) -> R`.
- **Lambdas** are written `fn(x) => expr`:
  - Parentheses are always required, even for one parameter.
  - The body is a single expression. Anything longer is a `def`, which is
    itself a value.
  - Parameter types are inferred from where the lambda is used, and can be
    written when they can't be: `fn(s: Student) => s.total`.
  - `->` comes before a type and `=>` before a body. `fn(s) -> s.total` is an
    error that suggests `=>`.
- **Closures.** A lambda can use any name in scope. Every binding is immutable,
  so capturing copies or shares the value, and there are no mutable-capture
  rules to learn.
- **List methods, chained TypeScript-style**:
  `students.filter(fn(s) => s.total > 50.0).map(fn(s) => s.name)`.
- No automatic currying or partial application. A lambda covers it:
  `fn(x) => add(1, x)`.

**Decided** (2026-12-06, OURO-21)

- **`str` methods.** `str` now has four methods: `s.contains(x)`,
  `s.startswith(x)`, `s.endswith(x)` and `s.lower()`. The first three take one
  `str` and return `bool`; an empty argument gives `True`. `lower` takes
  nothing, uses full Unicode lowercasing and returns `str`. There are no
  keywords, no tuple of prefixes and no start/end.
- `in` stays list-only. `"a" in s` is still an error, and its note points to
  `s.contains(x)`.
- `split`, `strip`, `join` and `chars` stay free functions. Other built-in
  types still have no methods.

**Decided** (2026-12-06, OURO-22)

- **Long method chains break one call per line.** Only a chain of two or more
  method calls does this, and only inside brackets. The formatter never adds
  parentheses, so a long chain at depth 0 keeps breaking its argument lists
  as before; so does a single long method call.
- The head (everything before the first method call, such as `self.items` or
  `f(x)`) stays on the first line. Each `.name(args)` goes on its own line at
  the head's indent, like a broken binary operator. A field access or `[i]`
  after a call stays on that call's line.
- The chain breaks all or nothing, and each argument list still fits or breaks
  on its own. Recorded as JC-033 in `judgment-calls.md`.

**Decided** (2026-12-01, OURO-7, settling what was proposed)

- **List methods.** `xs.map(f)`, `xs.filter(f)`, `xs.fold(init, f)`,
  `xs.sorted()`, `xs.sorted(key=f)`, `xs.any(f)`, `xs.all(f)` and
  `xs.find(f)`. Each returns a new value and leaves `xs` alone. (OURO-21 later
  gave `str` four methods; see "Decided (OURO-21)" below. The other built-in
  types still have no methods.)
  - `map(f: fn(T) -> U) -> list[U]`, `filter(f: fn(T) -> bool) -> list[T]`,
    `any`/`all(f: fn(T) -> bool) -> bool` (`False`/`True` on an empty list),
    `find(f: fn(T) -> bool) -> T | None` (the first match).
  - `fold(init: A, f: fn(A, T) -> A) -> A`. The starting value comes first,
    because it fixes the accumulator's type, and the callback takes
    `(acc, x)` in the same order: `xs.fold(0.0, fn(acc, x) => acc + x)`.
    `A` is the type of `init`. Only an `init` of `[]` or `None`, which
    can't say on its own, takes `A` from the expected type
    (`best: int | None = xs.fold(None, ...)`), so a wider expected type never
    widens the accumulator.
  - `sorted(key=f)` sorts by `f`'s result, `sorted()` by the elements
    themselves. `key` is keyword-only, as in Python. The sort is stable, so
    elements with equal keys keep their order. There is no `reverse=`:
    negate a number (`key=fn(s) => -s.total`) or use a tuple key.
  - Callbacks run in list order, once per element. `any`, `all` and `find`
    stop at the first element that decides the answer. `sorted` calls `key`
    once per element before sorting. An error raised by a callback stops
    the method at once and propagates.
  - On a `list[T | None]`, `find` returns `T | None` and can't tell "no
    match" from a matching `None` (as with `xs[i]`); `filter` doesn't
    narrow, so `[x for x in xs if x is not None]` is still how to drop
    `None`s.
- **Ordered types (`Ord`).** Sort keys (and `sorted()` elements) must be
  ordered: `int`, `float`, `str`, `Date`, a record that wraps an `int`,
  `float` or `str`, and tuples of ordered types (compared item by item). `bool`,
  optionals, records, enums, lists, functions and type parameters are not.
  `float` keys sort by IEEE total order, so a sort never fails: `-0.0`
  before `0.0`, and `nan` after every number. For generic code, see the `T: Ord` bound
  under Equality, ordering, hashing.
- **Lambda return types.** A lambda may declare its result:
  `fn(s: Student) -> float => s.total`. The body is checked against it. A
  lambda never writes `raises` (see below); `fn(x) -> int raises E => ...`
  is an error.
- **`raises` on function types.** A function type carries its errors:
  `fn(A) -> R raises E1 | E2`. The clause belongs to the nearest `fn`, like
  `| None` in its result: `fn(str) -> int | None raises BadNumber`. In a
  `def`'s return type that means `def f() -> fn() -> int raises E:` returns
  a function that raises `E`; for an `f` that itself raises, parenthesize:
  `def f() -> (fn() -> int) raises E:`. Parentheses also make an optional
  function: `(fn(int) -> int) | None`.
  - A lambda's `raises` is inferred from its body. That is the one place
    `raises` is inferred, because a lambda has no signature line to write
    it on. Where a function type is expected, a lambda may raise any part of
    that type's set and has exactly the expected type.
  - `fn(A) -> R raises S` is accepted where `fn(A) -> R raises T` is
    expected when `S` is a subset of `T` (raising less is fine). Parameter
    and result types must match exactly; wrap a function in a lambda to
    convert (`fn(x) => f(x)` turns `fn(int) -> int` into
    `fn(int) -> int | None` where that is expected).
  - The list methods are generic over the callback's errors: a call raises
    exactly what its callback raises, so `xs.map(parse)` raises what `parse`
    raises and `xs.map(fn(x) => x + 1)` raises nothing. Your own functions
    get the same with an error type parameter (OURO-4):
    `def apply[E](f: fn(int) -> int raises E, x: int) -> int raises E`;
    `E` is inferred from the argument's set (`None` when it raises nothing),
    and is one type, not a union.
- **What is a function value.** A top-level `def` (by name, or `mod.f`), a
  method as `Record.method` (unbound: it takes the record as its first
  argument, so `students.map(Student.average)` works), and a lambda. Not
  yet: generic `def`s, bound methods (`s.average` without a call), built-ins
  (`len`), contract hooks, enum cases, and methods of generic records; each
  is an error that suggests a lambda such as `fn(x) => len(x)`.
- **Calling a function value** is `f(x, y)`: positional arguments only,
  because a function type has no parameter names. A record field of a
  function type is called the same way: `rule.check(x)`.
- **Function values are not `Eq`.** `==`, `!=`, `in` and a `T: Eq` argument
  reject them (and lists, tuples and records holding them). They can't be
  printed or formatted either.
- **Lambda parameters follow the binding rules.** They can't shadow a name
  in scope (`fn(s) => ...` inside a function with a local `s` is an error),
  `_` binds nothing, and they are never reported as unused.
- A top-level value that refers to itself, even inside a lambda, is still a
  dependency cycle. Write a `def` for a recursive function.
- **Lowering.** A function value is `ouro_rt::Func<dyn Fn(A, B) ->
  Result<R, __Raised>>`, an `Rc` of a closure. Every function value returns
  a `Result`, whatever its `raises`, so a smaller `raises` set and an error
  parameter at `None` need no adapter; a call whose set is empty unwraps the
  `Ok`. A lambda is a `move` closure that owns clones of the locals it uses
  (an `Rc` increment at most; bindings are immutable, so there is nothing to
  keep in sync). A `def` used as a value is wrapped in a closure that calls
  it. The list methods are runtime functions that take the callback as
  `&dyn Fn` and return a `Result`, so a callback's error leaves the method
  with `?` and then follows the usual failing-call lowering.

**Proposed**

- Later, only if people ask to chain their own functions: UFCS (`x.f(y)` means
  `f(x, y)`) or a `|>` pipe.

## Records

**Decided**

- The guiding rule: a record's fields describe what it stores, its properties
  describe what can be computed, and its constructors control which values are
  valid.
- Records are nominal and immutable. They have named, typed fields, explicit
  defaults, methods, and computed properties.
- Construction and record patterns always use named fields:
  `Entry(debit=..., credit=...)` and `case Invoice(state=Draft)`. Reordering
  fields never changes what existing code means. Positional construction is
  deferred, not ruled out.
- `replace(record, field=value)` creates an updated copy and is type-checked
  like a constructor.
- Model lifecycle state as a variant in one field, not as correlated fields.
  `status = APPROVED` alongside `approved_on: Date | None` allows invalid
  combinations. `Approved(on: Date)` makes the date required exactly where it
  applies.
- Properties are read-only and recomputed on every access. They are meant for
  derivations such as `total_cents`. Immutability does not make a property
  pure, and compiler-enforced purity is a separate decision.
- Generated equality depends on the fields supporting equality (see Equality).
- The default codec covers stored fields only. An API that needs a computed
  value puts it on a response record explicitly.
- A record keeps an invariant by implementing `Checked` (see "Contracts and
  implementations"): every way of building it runs `check`. `check` can't
  build its own type.
- Invariants start with smart constructors that `raise` an error type. When a module
  keeps raw construction private, `replace` and generated decoders must
  respect that boundary too.
- Visibility is a keyword. Names are public by default, and `private` hides a
  declaration or field outside its file. A private field cannot be named
  outside its file, so code there cannot construct the record, `replace` it,
  or match on that field.
- Docstrings: a record's docstring is the first line of its body, and a
  field's goes on the next line, indented one level deeper (a wrapped record
  may have a docstring-only body). They mean nothing beyond documentation;
  hover shows them. `"""` is not a general string literal.
- **Records that wrap one value** (decided 2026-12-05, replacing the working
  name `newtype` and the overnight spelling `newtype InvoiceId = str`; Phil:
  "a newtype is just a record"). `record Name(Base)` declares a nominal record
  wrapping exactly one value of `Base`. It is the language's distinct type:
  - `record InvoiceId(str)` is the one-line form. With a body,
    `record Cents(int):` holds methods, properties and `implements`, like any
    record; `implements` goes after the parentheses:
    `record X(str) implements Eq:`. It can't declare fields.
  - Construction is positional, `InvoiceId("inv-1")` (`InvoiceId(value=...)`
    also works); unwrap with `.value`.
  - It has its base's representation, `Eq`, ordering and hash. Printing it is
    an error that suggests `.value`, and it takes no format spec (JC-002).
    It can't be an error type, and it has no pattern (match on `.value`).
  - `newtype` is not a keyword. Writing `newtype X = Base` is an error that
    suggests `record X(Base)`.

```python
enum InvoiceState implements Eq:
    Draft
    Approved(on: Date)

record Invoice implements Eq:
    id: InvoiceId
    lines: list[Line]
    state: InvoiceState = InvoiceState.Draft

    property total_cents(self) -> int:
        return sum([line.cents for line in self.lines])

approved = replace(draft, state=InvoiceState.Approved(on=feb_14))
```

**Proposed**

- Default values are constants for now: literals, enum cases, or `None`.
- Methods take an explicit `self`.
- Properties are declared as `property name(self) -> T:`, not with a decorator,
  so they share the uniform declaration header.
- Ordering and hashing are not generated for now.
- A record with private fields gets no automatic decoder. Decoding goes
  through its smart constructor, and a validation failure becomes a decoding
  error.

## Enums, ADTs, and patterns

**Decided**

- One `enum` construct covers simple enums, variants with payloads, and generic
  ADTs.
- Payload fields are named, like record fields.
- In expressions, constructors are always qualified:
  `Account.SUPPLIES_EXPENSE`, `Shape.Circle(radius=2.0)`. The only
  exception is `None`, which is in scope everywhere.

```python
enum Account:
    SUPPLIES_EXPENSE
    ACCOUNTS_PAYABLE

enum Shape:
    Circle(radius: float)
    Rect(width: float, height: float)
    Empty
```

- Patterns follow OCaml, using Python's `match`/`case` syntax:
  - In a pattern, a capitalized name is a constructor and a lowercase name is a
    binding. User-defined types and variants must be capitalized.
  - Constructors are unqualified in patterns and resolve against the type of
    the value being matched.
  - Patterns can be nested, use or-patterns (`A | B`), `as` bindings, list
    patterns, and guards (`case Rect(w, h) if w == h:`).
  - Missing cases and unreachable cases are compile errors, not warnings.

```python
match find_invoice(invoice_id):     # returns Invoice | None
    case None:
        return []
    case invoice:                   # binds; invoice is an Invoice here
        return [...]
```

**Proposed**

- Enum values use Swift's semantics with Python's spelling:
  - Values are allowed only on enums without payloads, and are all or nothing.
  - The compiler generates `.value` and `from_value(...) -> T | None`.
  - Codecs use the value when there is one and the variant name otherwise.
  - Revisit whether persisted enums must declare values, so that renaming a
    variant cannot corrupt stored data.

```python
enum Account(str):
    SUPPLIES_EXPENSE = "5100"
    ACCOUNTS_PAYABLE = "2000"
```

## Errors

**Decided** (revised 2026-11-30, OURO-1; the full spec is
`control/tasks/OURO-1-spec.md`)

Ouro has Python's `raise`, `try` and `except`, over typed errors. The guiding
rule: push the complexity into the compiler, not the user. `Result`, `Ok`,
`Err` and `?` don't exist.

- **Error types.** An error is a value of a user-declared `record` or `enum`.
  Not `str`, `int`, an optional, a tuple, a list, a record that wraps one
  value (`record X(Base)`) or a contract. A
  type alias that names an allowed type is fine. Errors are otherwise
  ordinary data. (OURO-4) A generic `record` or `enum` is an error type:
  `Problem[int]` and `Problem[str]` are
  different error types, so `raises Problem[int] | Problem[str]` lists two.
  `except Problem[int](value=v):` and `except Problem[int] as p:` name the
  instantiation (type arguments are written only in `except`; a `match`
  subject already fixes them); a bare `except Problem:` catches every
  instantiation that reaches the `try`, and with a sub-pattern or `as` it
  needs exactly one. (OURO-5) Inside generic code the type arguments may
  mention the function's type parameters: `def check[E](e: E) -> int raises
  RuleFailed[E]`, a contract hook `raises Problem[S]`. `RuleFailed[E]` is then
  an error type like any other: raised, propagated, caught (`except
  RuleFailed[E] as f:`, `except RuleFailed:`) and re-raised. Each call
  instantiates it, so `run(..., Bad(...))` raises `RuleFailed[Bad]`. Such a
  type can't sit at an error position inside a type declaration
  (`rules: list[Rule[T, Problem[T]]]` in a `record`): only functions bind
  the parameters ("can be named only in the signature or body of a
  function").
- **`raises`.** `def f(...) -> T raises E1 | E2:` follows the return type and is
  a set of nominal types. A `def` without `raises` can't fail. Allowed on
  functions, methods and hooks; not on a `property` (use a method) and not on
  `main`. Duplicates are an error. The set is **exact**: every listed type must
  be able to escape the body, or the compiler says so. Exempt: contract hooks
  (required and default) and posting hooks that omit their signature (they
  inherit the contract's set). Nothing else is inferred. Function types carry
  `raises`, and a lambda's set is inferred from its body (Proposed, see
  [Functions as values](#functions-as-values)).
- **Contracts.** An implementation hook may raise a subset of its contract
  hook's `raises`. A call through a contract value uses the contract's set; a
  direct `X.hook(...)` call uses the implementation's own.
- **Error type parameters (OURO-4).** A type parameter in a `raises` clause
  (`def f[E](e: E) -> None raises E`, `contract Rule[S, E]` with
  `def check(s: S) -> bool raises E`) stands for an error type; so does a
  parameter passed where a type uses its own as one (`Rule[S, E]`), to a
  fixpoint, so there is no `E: Error` bound to write. It is bound by an
  ordinary type argument: `implements Rule[Order, OrderError]`,
  `list[Rule[Order, OrderError]]`, or inferred at a call. The argument is an
  error type, `None` (raises nothing: it drops out of every set it is in), or
  an error parameter of the enclosing declaration; one type, not a union (wrap
  several in an enum of your own). Mixing is fine (`raises E | BadInput`), and
  sets are deduplicated after substitution. A call's set is the callee's
  declared set with the arguments substituted, so a call with `E := None`
  needs no `try` and isn't highlighted. In generic code `E` is an opaque error
  type: it can be propagated, caught (`_`, a name, `except E:`, `except E as
  e:`; each fully covers it), stored, passed on and raised (`raise e`), not
  constructed, matched or printed. When a `try` has clauses for both concrete
  types and error parameters, a value goes to the clauses for its concrete
  type first, then to those for parameters in source order, then passes up.
  An implementation hook's set must be a subset of the contract hook's after
  substituting its `implements` arguments.
- **`raise`.** `raise e` is a statement that leaves the function. A bare
  `raise` inside an `except` block raises the error being handled again.
  `raise ... from` is rejected: put the cause in a field of the error. Success
  returns plainly (`return x`).
- **Propagation, with no marker at call sites.** A call to a function that can
  raise passes its errors up on its own, anywhere an expression can go
  (arguments, f-strings, conditional arms, `and`/`or`, `match` subjects,
  comprehensions). An error that would leave a function without being declared
  is reported at the call or `raise` that causes it. Top-level values can't
  call something that raises. Editors will highlight failing calls (OURO-3).
- **`try`/`except`.** `try:` with one or more `except <pattern> [if guard]:`
  clauses; no `else` and no `finally` (errors return early instead of
  unwinding; resources that need closing are lent, see
  [Lending and cleanup](#lending-and-cleanup)). Patterns are resolved against
  the error types that can reach the `try`: `_` or a bare `except:`; a
  lowercase name when exactly one type is left; a type name (`except E:`, new
  for enums); a case of exactly one enum (`except NotFound(id=i):`); a record
  pattern; `|` alternatives, which may span types; `as`, nested patterns and
  guards. Coverage is computed per type with the same machinery as `match`:
  a fully covered type stops at the `try`, any other type passes up whole and
  must be declared further out. A clause that can never run, a pattern for an
  error the body can't raise, and a `try` that can't raise are errors. Errors
  raised in a handler go outward, not to sibling clauses. Bindings are
  block-scoped, as in `if`.
- **One-line `x = expr except ...:`.** On a call that can raise it handles every
  error of the whole expression (`except:` ignores it, `except e:` needs
  exactly one error type); errors take precedence, so a raising `-> T | None`
  keeps its optional and `None` is handled by a second `except:`. On a
  `T | None` that can't raise it unwraps, as before. The block must leave the
  function with a `return` or a `raise`. The conversion idiom:
  `n = parse_int(s) except: raise ConfigError.NotANumber(s)`.
- **`main` can't raise.** A `raises` clause on `main` is an error, and so is a
  failing call or `raise` that would escape it. Runtime traps (overflow,
  division by zero, stack, memory) are unchanged and exit with status 101.
- **Lowering.** Early returns, no unwinding. One crate-level enum has a
  variant per (closed) error type; a function that can raise returns
  `Result<T, __Raised>`, so subset relations need no conversions. Which
  functions and hook fields return a `Result` is decided by the *declared*
  set (even just `{E}`), not by an instance; a call whose substituted set is
  empty is lowered to unwrap the `Ok`. A small `__Error` trait, implemented
  for every error type and for `()` (`None`), lets generic code raise and
  catch a value of an error parameter. Failing
  calls become a `match` that returns or breaks out of the enclosing labeled
  block (a `try` body or a one-line `except`); comprehensions that contain a
  failing call are lowered as loops. A self call inside a `try` body of a
  function that can raise is an ordinary call, so the `try` still sees its
  errors; fallible tail recursion elsewhere still runs in constant stack.
- Outcomes you want to keep as data (rather than raise) go in your own enum or
  record.

## Lending and cleanup

**Decided** (2026-12-05). Built in OURO-23; the internal calls were made unreviewed, see JC-034 in `docs/judgment-calls.md`. Lowering: `docs/architecture.md`. Came from the `session` dependency in
`serve.md`.

Some values need cleanup after use: a transaction commits or rolls back, a
database disconnects. Errors return early instead of unwinding, so there is no
`finally`. Instead, a function **lends** its value, and the cleanup is written
right after the setup.

```python
def transaction(db: Database) -> Session lends:
    session = db.begin()
    outcome = yield session
    match outcome:
        case Outcome.Ok:
            session.commit()
        case Outcome.Failed:
            session.rollback()

with transaction(db) as session:
    _ = session.add(User, handle="alice", name="Alice")
```

- **`lends` in the signature.** `def f(...) -> T lends:` says calling `f`
  lends a `T` for a while instead of returning one. It comes after the result
  type and before `raises`: `-> Ledger lends raises NotFound`. Function types
  carry it too: `fn(Database) -> Session lends`.
- **`yield` exactly once.** A lending function yields its value exactly once
  on every path that doesn't raise. Not twice, not inside a lambda, and not in
  a function without `lends`. The code before `yield` is setup, and the code
  after it is cleanup. The cleanup sees the setup's bindings.
- **`yield` gives back an `Outcome`.** `Outcome` is a built-in enum:
  `Outcome.Ok` if the borrower finished normally, `Outcome.Failed` if it
  raised. `yield value` without a binding ignores it. The borrower's error
  isn't passed in: its type could be anything, and it carries on outward
  after the cleanup.
- **Cleanup can't raise.** Once the borrower is done there is nowhere for an
  error to go. A failure inside the runtime during cleanup (a commit the
  database refuses) is a runtime failure.
- **If setup raises, nothing was lent,** so no cleanup runs and the error goes
  to the caller.
- **No `return`, except to pass a loan on.** `return g(...)` is allowed when
  `g` lends the same type: the caller borrows from `g` directly. This is how a
  `dependency` reuses `transaction` without copying it.
- **Only two things can borrow.** A plain call to a lending function is an
  error at the call: `transaction lends a Session; use
  with transaction(db) as session:`. A borrower is either:
  - `with f(...) as name:`, a statement. The block uses `name`, and the cleanup
    runs when the block ends, whether that's by reaching the end, a `return`
    (`Outcome.Ok`) or an error (`Outcome.Failed`, then the error goes on).
    `name` can't be used after the block. One resource per `with`; nest them
    for more.
  - A library form that drives the loan itself, such as `dependency` in
    `serve.md`.
- **Lowering.** The compiler splits the body at the `yield` into setup and
  cleanup, keeping the setup's bindings for the cleanup. `with` becomes setup,
  block, cleanup, with the block's early returns and errors routed through
  the cleanup.

Not chosen:

- **`yield` only inside `dependency`** (the first `serve.md`). A library form
  can't give a keyword a meaning the language doesn't have, and scripts
  couldn't reuse the cleanup.
- **`-> Scoped[T]` as a type.** A loan would be a value that can be passed
  around, but a mistake would show up where the value is used, not at the
  call.
- **A `yield` in the body and nothing in the signature.** The signature
  would say a plain call returns a `T`, and it doesn't.
- **Generators (`yield` many times, `Seq[T]`).** Discussed and set aside
  until a real program needs lazy sequences. If they come, they'd be a
  reusable recipe that runs from the start on every read, never a cursor that
  changes as you read it.

## Contracts and implementations

**Decided**

- A `contract` declares an extension point:
  - A hook declared without a body is required.
  - A hook declared with a body is a default that implementations may override.
  - A field-style declaration (`id: str`) is a required constant.
- Inside a contract, a default hook calls the current implementation's other
  hooks explicitly through `Self`, as in `Self.lookup_key(source)`.
- Engine-owned behavior is an ordinary function outside the contract, so no
  implementation can override it.
- A contract gives its hooks their own error type with a type parameter:
  `contract Rule[S, E]` with `def check(s: S) -> bool raises E`. Each
  implementation binds it explicitly, `module Positive implements
  Rule[Order, OrderError]`, or `Rule[Order, None]` for one that raises
  nothing. It is a parameter and not an associated type because contracts are
  values (a catalog is `list[Rule[Order, OrderError]]`), so the error type has
  to be part of the value's type. See "Errors".
- `module X implements Contract[T]:` declares a named, stateless
  implementation. It supplies constants as `id = "..."`, and its hooks can be
  called directly, as in `X.entries(invoice)`.
- Immutable top-level declarations are allowed.
- Apps build catalogs explicitly. Importing a module never registers anything.
- `Checked` is a built-in contract, imported with `from checks import
  Checked`. It has one hook, `def check(self) -> None raises Invalid`.
  Constructors, wraps and `replace` of a record that implements it run `check`
  and count as raising `Invalid`. Only records can implement it, and a record
  has one contract (`implements Checked` or `implements Eq`, not both).
  A constructor or wrap whose every explicit argument is a constant (a
  literal, `None`, or a negated number; field defaults are always constant) is
  checked while compiling: the compiler builds and runs a probe program that
  runs its `check`, and a failure is a compile error at the call. Such a build
  doesn't raise, so `Handle("phil")` works at top level and a `try` around only
  constant builds is the usual "nothing can raise" error. `replace`, nested
  constructor calls and computed arguments stay at runtime and raise.
- `Json` is a built-in contract, imported with `from json import Json`. A
  record or enum that implements it gets `v.encode() -> str` and
  `X.decode(text) -> X raises ValidationError`, generated by the compiler. A
  field whose type isn't `Json` is an error at the declaration. A type can't
  declare its own `encode` or `decode`. A record has one contract, so `Json`
  can't combine with `Checked` or `Eq`. A single-value record is `Json` when
  its base is. Generic records are `Json` per concrete type, and a type
  argument that isn't `Json` is an error at the call.

```python
contract PostingRule[Source]:
    id: str
    def lookup_key(source: Source) -> str
    def entries(source: Source) -> list[Entry]

def diff[Source](rule: PostingRule[Source], source: Source, ledger: Ledger) -> PostingDiff:
    ...
```

## The `posting` form (milestone 3)

**Decided**

- `posting X(Source):` is a compiler-defined form for milestone 3. The
  compiler owns its syntax and expansion, but `from ledger import posting`
  identifies the ledger's contract. The compiler checks against that
  declaration and does not treat any type name as globally special. This is a
  stepping stone to library-defined forms.
- The form:
  - binds the source type once and infers hook signatures from the contract;
  - checks every hook against the contract and reports errors at the
    declaration;
  - requires an explicit `id`, so renaming the implementation leaves its ledger
    identity intact;
  - keeps `X` as the rule itself and generates exactly one extra member,
    `X.descriptor`.
- **One catalog per source type for milestone 3.**
  - A `PostingDescriptor[Invoice]` is one rule's stable ID plus a callable
    implementation of `PostingRule[Invoice]`.
  - A `PostingCatalog[Invoice]` is the app's collection of those descriptors,
    with lookup, iteration, and dispatch.
  - `InvoiceRecognition` and `InvoiceTax` can have different implementations
    while contributing the same descriptor type.
  - A catalog spanning unrelated source types waits until an example needs it.
- Duplicate IDs are detected when the catalog is built, because a catalog built
  from computed values needs that check anyway. A compile-time diagnostic for a
  literal list is a later improvement.
- `lookup_key` returns a `str`: only the source key. The engine combines it
  with the rule's `id`.
- `PostingFactory` is dropped. Rules return plain `Entry` records, and the
  engine validates them and attaches metadata.

```python
from ledger import posting

posting InvoiceRecognition(Invoice):
    id = "invoice_recognition"

    def lookup_key(invoice):
        return invoice.id.value

    def entries(invoice):
        match invoice.state:
            case Draft:
                return []
            case Approved(on=date):
                return [Entry(effective_date=date, debit=Account.SUPPLIES_EXPENSE,
                              credit=Account.ACCOUNTS_PAYABLE, cents=invoice.total_cents)]

rules = PostingCatalog(descriptors=[InvoiceRecognition.descriptor, InvoiceTax.descriptor])
```

**Proposed**

- `id` must be a string literal, so it stays stable and searchable.
- Building a catalog raises `DuplicateRuleId` (`-> PostingCatalog[Invoice]
  raises DuplicateRuleId`), so a duplicate is a typed failure, not a trap.

## Web forms

Built in OURO-9; the calls were made unreviewed, see JC-031 in `docs/judgment-calls.md`. Design: `docs/web-forms.md`.

- `group`, `detail`, `listing` and `action` are compiler-known forms, available once imported from the shipped `web` library. Libraries can't define forms in Ouro yet; the parser shape is generic so `model` and `dependency` can reuse it.
- There is no HTTP server. `handle(Router, Request) -> Response` runs a request. `serve()`, guards and the test client wait for OURO-11.
- A group has a path and a `load` function taking one id (`int`, `str`, or a record wrapping one). An id that doesn't decode is a 422.
- Routes: `GET <path>/<id>`, `POST <path>/<id>/actions/<name>`, `POST <path>/actions/<name>`, `POST <path>/query`. An unmatched route or a wrong method is a 404 with an empty body.
- A listing returns an in-memory `list[T]` and the form pages it (`limit` 1 to 200, default 25; `offset` 0 or more).
- A listing may instead return a query, in practice `session.query(M).map(f)`, and then the form pages it in SQL: a `COUNT(*)` for `total`, then `LIMIT/OFFSET`. Order is the request's `sorts`, the declared `sort=`, the query's own `order_by`, then the id, with nulls last. `sort=` is a list of columns of `M` (an id column is allowed), checked at compile time, and is an error on a listing that returns a plain list. A request's `sorts` (`{"column", "direction"}`) may only name `sort=` columns. Built in OURO-29 (JC-039).
- `search=` on a query listing is a list of `str` or `str | None` columns of `M` (own or through relationships), checked like `sort=`; `.desc` is an error. A request's `search` (string or `null`, trimmed; empty means none) keeps the rows where any column contains it, case-insensitively (ASCII only, `%` and `_` literal), and adds a rank-first order: rows matching more columns come first, then the usual order. `total` counts only the matches. A non-null `search` on a listing with no `search=` columns is a 422, and so is a value that isn't a string or `null`. Built in OURO-30 (JC-040).
- `filters=` on a query listing is a list of columns of `M` (own or through relationships), checked like `sort=`; the column type decides the filter kind (`text`, `enum`, `range`, `date`, `boolean`, plus `null` for `T | None`; ids take `enum`). A request's `filters` are decoded and ANDed into the SQL before search, `total` and paging; every problem goes into one 422 that lists what was accepted. A request may also sort by orderable filter columns. Built in OURO-31 (JC-041).
- `available` gives a 403, `disabled` gives a 409 with the reason. Returned and raised errors differ only in which list declares them; each error's `status` becomes the response status.
- Wire names come from `Router.names` and apply to every decode and encode in `handle`.
- A form parameter typed `orm.Session` is the request's session, matched by type and not decoded. A form takes at most one; a second is an error. Listings may take one too.
- `Router(database=...)` supplies the database. An endpoint that uses a session (a `Session` parameter, or a group whose `load` takes one) runs in one transaction that starts before decoding, commits when the status is below 400, and rolls back on every 4xx and 5xx. Traps: no database on the router, a session already open on that database, a failed COMMIT. Built in OURO-28 (JC-038).
- Any other typed parameter that isn't `Json` (a dependency) is a compile error until OURO-11. The `orm.session` dependency of `serve.md` stays with OURO-11.

## ORM models and writes

Built in OURO-24; the calls were made unreviewed, see JC-035 in `docs/judgment-calls.md`. Design: `docs/orm.md`. Queries and relationship loading are below.

- `model` is a compiler-known form, available once imported from the shipped `orm` library. Its only setting is `table="..."`, a string literal. The body is record fields.
- A model is a nominal, immutable record. `id: UserId` declares the id type `UserId`, a `record UserId(int)`. A model can't be constructed directly and doesn't implement `Json`.
- A field typed as another model is a relationship, stored as `<field>_id` (`author: User` gives `author_id: UserId`; `User | None` gives a nullable id). Reading `post.author` needs the query to `.load` it (see "ORM relationship loading").
- Field defaults are any expression typed against the field (`now()`, `Role.Guest`), evaluated at `add` time. Column types: `int`, `float`, `str`, `bool`, `DateTime`, `Date`, and payload-free enums.
- `connect(path)` opens SQLite (`":memory:"` works). `create_tables(db)` creates every model's table if missing.
- `with transaction(db) as session:` commits when the block ends and rolls back when it raises.
- `session.add(Model, field=value, ...)`, `session.update(row, field=value, ...)` and `session.delete(row)` are checked at compile time (missing, unknown or mistyped fields, `id=`). Rows are immutable: `add` and `update` return the new row.
- SQLite errors, a missing row on `update`/`delete` and a nested `transaction` trap at runtime.

## ORM queries

Built in OURO-25; the calls were made unreviewed, see JC-036 in `docs/judgment-calls.md`. Design: `docs/orm.md`.

- `session.query(Model)` returns a `Query[T]`. No new syntax. `where`, `order_by`, `limit`, `offset` and `select` build; `all`, `first`, `count`, `exists`, `update` and `delete` run.
- A query becomes one SQL statement with `?` placeholders. The SQL text is fixed at compile time; a part of a condition that uses no column is ordinary Ouro and is sent as a value.
- Columns are only valid inside query methods. A column through a relationship adds a join (`LEFT JOIN` when any step is optional) and has an optional type then. Unknown columns and expressions with no SQL form are compile errors.
- `select` takes one column, goes last, and its query can be used in `in`. `update` and `delete` return the number of rows changed.
- `q.map(f)` returns a hidden `MappedQuery[T, U]` with no methods. It exists for web listings, which page the query in SQL and then apply `f` to each row (OURO-29, JC-039).
- `.load` and the "not loaded" check are in "ORM relationship loading".

## ORM relationship loading

Built in OURO-26; the calls were made unreviewed, see JC-037 in `docs/judgment-calls.md`. Design: `docs/orm.md`.

- `.load(Post.author, Post.author.team)` is an ordinary method call, so there is no new syntax. Every step of a path must be a relationship; a plain column is an error. It goes before `select`.
- A load becomes a JOIN (LEFT JOIN when a step is optional), shared with a `where` on the same path. `post.author` then has the model's type, or `User | None` when optional.
- Loaded rows live in hidden slots on the row. Equality and printing ignore them.
- After type checking, an analysis works out which relationships each function reads and which each value has loaded. It follows bindings, `if`/`match`/`try` merges (only what every branch loads counts), lists, comprehensions, list methods with lambdas, optional narrowing, function calls and returns (across modules, including functions passed by name to `map` and `filter`), and a loaded relationship's own loads.
- Reading one that isn't loaded is a compile error naming the read and where the value came from, with the fix `.load(...)`. Only the first missing step is reported.
- Values from record fields, dicts and globals count as nothing loaded. `session.add` and `session.update` return rows with nothing loaded.
- A function value chosen at runtime is assumed to read every relationship its parameter type can reach.
- Hover and go-to-definition work on `.load`, its path steps and `post.author`.
- A group's `load=` takes `(id)` or `(Session, id)`, and what it loads counts toward the not-loaded check of every detail and action of the group, including `available=` and `disabled=` (OURO-28, JC-038).

## Dependencies

Built in OURO-32; the calls were made unreviewed, see JC-042 to JC-056 in `docs/judgment-calls.md`. Design: `docs/serve.md`.

- `from deps import dependency, Scope, Dependency`. `dependency name(params) -> T` is a form: its parameters are its own dependencies and `T` is what it provides. `scope=Scope.App` or `Scope.Request` (the default); `lends` and `raises` work as on a function, and request-scoped errors must implement `Json` and have a `status`.
- A form parameter whose type implements `Json` is decoded from the request; any other typed parameter is a dependency, matched by type. Two parameters of one type get one value.
- `dependencies=[...]` goes on `Router(...)`, `group` and members. The closest layer wins; a duplicate in one list, a missing dependency and a loop are compile errors.
- Dependencies are created lazily after decoding, in first-need order, and cleaned up in reverse with an `Outcome`: `Failed` if a dependency, `load` or the handler raised, `Ok` otherwise (a returned error record is `Ok`).
- App-scoped dependencies, including ones that `lend`, are created once when `serve(APP, port=)` starts, in dependency order, and cleaned up in reverse with `Outcome.Ok` on Ctrl-C (OURO-34, JC-067 to JC-076). One that raises at startup traps before anything listens. Without `serve`, a non-lending one is still created on first use through `handle`; a lending one traps there. They can't need request-scoped ones.
- `orm.database` and `orm.session` are ordinary dependencies. A group's `load=` takes dependency parameters, then the id last.

## Guards

Built in OURO-33; the calls were made unreviewed, see JC-058 onward in `docs/judgment-calls.md`. Design: `docs/serve.md`. Fixtures: `tests/fixtures/guards/`.

- A guard is a top-level `def` that returns `None` and raises to refuse the request. Its parameters are all injected (`Json` ones too), so a guard never reads the body. What it raises must implement `Json` and have a `status`.
- `guards=[...]` goes on `Router(...)`, `group` and members, as a literal list of top-level function names. Names have the type `web.Guard`.
- Guards add up, outside in: the Router's, the group's, then the member's, each in list order. A guard listed at several layers runs once, at the outermost; that is not an error.
- Order in a handler: decode (422), guards, then `load`, `available=` (403), `disabled=` (409), the body. A guard that raises gives cleanup `Outcome.Failed`.
- `Request` comes from `web` and is a built-in request-scoped dependency. A listed dependency that returns `Request` replaces it. An app-scoped dependency asking for it is an error.
- `Request.headers` is a list of pairs. `request.header(name)` ignores case and returns the first value or `None`. `request.bearer()` returns the token of `Authorization: Bearer ...` or `None`.
- The compiler works out each member's error list: 422 if it decodes input; what its guards, request-scoped dependencies and `load` raise; 403 and 409 when `available=` or `disabled=` is set; what the handler raises and error records in its return union with a `status`. The 404 for an unmatched route and the 500 are left out. The list is deduplicated across Router sites and sorted by status, then name. Hovering a member in the language server shows it, with its guards.

## Modules and files

**Decided**

- Visibility uses the `private` keyword, and names are public by default (see
  Records).

- Built-in modules exist alongside project files, and their names are not in
  scope until imported, as in Python (`from math import exp, log`), so a file
  using them still runs unchanged in Python. `math` is the first (`exp` and
  `log`, `float -> float`, IEEE edge cases like float `/` and `**`); it is the
  home for `sqrt`, `pi` and similar later. The prelude stays empty. A project
  file named `math.ouro` takes precedence over the built-in module.
- Library modules may also be written in Ouro and shipped inside the compiler.
  They are found the same way (`from <name> import`), and a project file of
  the same name still wins.
- `checks` is the first shipped library module (written in Ouro). It holds
  `record Invalid:` with `message: str`, and the rules `length`, `matches`,
  `between` and `max_items`, each returning `None` or raising `Invalid`. It
  also exports the built-in contract `Checked` (see "Contracts and
  implementations"), which the resolver provides because it can't be written
  in Ouro yet.
- `ouro_regex` is an internal module with one function, `full_match(s, pattern)
  -> bool`. Only shipped library files can import it. In a project file the
  import is the usual "no module named" error, and a project file named
  `ouro_regex` never replaces it for a library file.
- `json` is a shipped library module (written in Ouro). It holds `record
  Problem` (`path`, `message`) and `record ValidationError` (`problems`,
  `status: int = 422`), and exports the built-in contract `Json`, which the
  resolver provides like `Checked`.

**Proposed**

- A file is a module and a directory is a package. There are no `__init__`
  files and no module declarations.
- Imports are `from x import a, b` and `import x`. There is no `import *`.
- Import cycles are not allowed.
- An inline `module` exists only as a contract implementation for now, not as
  a general namespace.

## Regular expressions

**Decided**

- `checks.matches` uses a small built-in engine. A pattern always matches the
  whole string, so there are no anchors.
- Supported: literals, `.`, classes `[abc]` and `[^abc]` with ranges (`a-z`),
  `\d \w \s` (ASCII only), `\` before punctuation for a literal, the
  quantifiers `*`, `+` and `?`, groups `( )`, and `|`.
- Not supported: `{m,n}`, lazy quantifiers (`*?`), backreferences, and `^` and
  `$`. They are invalid patterns.
- An invalid pattern stops the program at runtime
  (`runtime error: invalid pattern "<p>": <reason>`), as other runtime
  failures do.

## State

**Proposed**

- Milestone 4 stays pure: `diff` returns the adjustment as a value, and
  committing it returns the next ledger value.
- Explicit state (services, dependencies, I/O handles) is designed alongside
  milestone 5's actions and runtime.

## Open questions

- Whether `float` supports ordinary `==` despite not being `Eq`, and whether
  Ouro needs a float type with total equality.
- What `Date` needs beyond equality. The closed-period policy in milestone 4
  compares dates, which implies `Ord`.
- How actions receive dependencies (repository, I/O), and what the standard
  library provides for HTTP and JSON.
- Syntax highlighting, and telling language keywords apart from library
  keywords. The current lean is that library keywords must be imported, with
  LSP semantic tokens to color them.

## Decided overnight (needs Phil's review)

Small gaps the docs didn't cover, decided by the overnight controller with the
simplest answer that fits the core thesis. Each is cheap to change.

- **`check` doesn't require `main`.** Only `ouro run`/`ouro build` require
  `def main() -> None`, because v1 library modules have no entry point.
- **Printing a distinct type** (`record InvoiceId(str)`) is an error that
  suggests `.value` (consistent with "conversion is explicit"); records
  aren't printable. (Its spelling, decided here as `newtype InvoiceId = str`,
  was replaced on 2026-12-05: see [Records](#records).)
- **`Date` and `Ord` on scalars:** `Date` implements `Ord`; `< <= > >=` work
  on `int`, `float`, `str`, and `Date` (settled before the night began).
- **Catalog build** raises `DuplicateRuleId` (`-> PostingCatalog[S] raises
  DuplicateRuleId`)
  (settled before the night began).
- **Float division by zero** follows IEEE (`1.0 / 0.0` is `inf`, `0.0 / 0.0`
  is `nan`) instead of trapping, since `float` is a 64-bit IEEE float and only
  *integer* division by zero is an accepted trap.
- **List indexing:** `xs[i]` is `T | None`; a negative or out-of-range index
  is `None`. No Python-style negative indexing (it hides off-by-one bugs).
- **`range(stop)` / `range(start, stop)`** return `list[int]`, so grids and
  tables don't need hand-written recursion to build `[0..n)`.
- **`Date` construction:** `Date.of(year, month, day) -> Date | None` is the
  checked construction path; `Date` has `.year`/`.month`/`.day`, `Eq`, `Ord`,
  and prints in ISO form (`2026-02-14`).
- **Tail position through conditional expressions:** in
  `return f(a) if c else g(b)`, each arm is in tail position, so a self call
  there compiles to a loop like `return f(a)`.
- **Number literals follow Python:** `007` and `1__0` are errors.
- **`str(x)` accepts exactly what f-strings accept**, optionals included
  (`str(None)` is `"None"`), so `print`, f-strings and `str` agree.
- **Float `**`** follows IEEE (`0.0 ** -1.0` is `inf`), like float `/`.
- **`len(s: str) -> int`** counts Unicode code points, as in Python (the
  same name as `len` on lists).
- **Judgment calls** (tier-C questions decided overnight at Phil's request)
  are in `docs/judgment-calls.md`: JC-001 converting NaN to `int` joins
  integer division by zero as an accepted "for now" runtime failure;
  JC-002 f-string format specs are a strict, compile-time-checked Python
  subset `[<|>][0][width][,]`; JC-003 no `str * int`.
- Details from task 016: tail position goes through nested conditional
  expressions and parentheses; number-literal errors use Python's exact
  wording; `str("s")` is accepted (it's in the f-string set). A literal
  `None`-typed value (e.g. `str(None)` written out) stays unprintable, like
  `print(None)`; an optional *holding* `None` prints `None`.
- **Parenthesized imports:** `from m import (a, b,)` across lines with an
  optional trailing comma, as in Python; the formatter uses it for imports
  that don't fit on one line.
- **Text built-ins** (JC-010, built with `examples/report`): `chars(s)`,
  `split(s, sep)`, `parse_int(s) -> int | None` (optional sign, ASCII
  digits; out of range is `None`). This is the `int("...")` parsing that
  "Data-dependent lookups" anticipates, spelled `parse_int`.
- **`checked_mod` and `checked_pow`** (request 037, `examples/parse`): the
  rest of the `checked_*` family. `checked_mod(a, b)` is `None` only when
  `b == 0` and otherwise follows `%`'s floor semantics. `checked_pow(b, e)`
  is `None` when `e < 0` or the result overflows. `checked_pow(x, 0) == 1`.
- **Two diagnostics** (task 036 review):
  - Using an unhandled `T | None` result as a `T` (typically a missing
    `except:`) reports one error at the first use, not follow-on mismatches.
    Its note says where the value came from and how to handle it: `except:`
    or an `is None` check.
  - `f"{x=}"` (Python's debug form) gets its own message instead of
    "unsupported format spec": it isn't supported, so write `x={x}`.
- **Messages for Python habits** (task 041, cold-start user test). When
  Python code meets a missing Ouro feature, the error names the Ouro way:
  - `s.split(x)` and other method calls on built-in types → "`str` has the
    methods `contains`, `startswith`, `endswith` and `lower`; for this, call
    the function `split(s, sep)`". Name the matching free function when one
    exists (`split`, `join`, `strip`, `chars`, `len`).
  - `{` where an expression starts → "Ouro has no dict or set literals",
    with a note to use a list of records or tuples.
  - `for` → also mention comprehensions for building a list.
  - A built-in used as a value (`key=len`) → lead with "functions can't be
    used as values yet".
  - `ouro <cmd> --help` prints that command's own usage.
- **Two more messages** (task 045, second cold-start test):
  - `except` after an expression that isn't a binding's right-hand side
    (`return xs[i] except: ...`): "`except` can only follow a binding:
    `x = expr except: ...`", with a note to bind first.
  - Tuple unpacking in a comprehension's `for`: the note shows the working
    shape, a helper function that does `match t: case (a, b):`, called from
    the comprehension.
