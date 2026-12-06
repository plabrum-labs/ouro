# Judgment Calls

These are open tier-C design questions that were decided overnight by a
judgment-call agent, at Phil's request, so the build could carry on without
waiting for him. Each call is grounded in `design.md`, `decisions.md` and the
milestone docs, and it picks the option that adds the fewest new ideas. Every
call can be reversed, and **every call needs Phil's review**. Until he has
reviewed them, treat them like the "Decided overnight" items in
`decisions.md`: built, but cheap to change.

## JC-001: `int(x)` on NaN

**Question.** `int(x: float) -> int` traps on NaN
(`runtime error: can't convert `nan` to `int` at file:line:col`). `int(inf)`
and `int(1e300)` trap as integer overflow, which is already an accepted
runtime failure. NaN is not on the list in `decisions.md` (Core principle), so
this is a runtime failure that neither the type system nor the docs mention.
See [`control/requests/001-int-of-nan.md`](../control/requests/001-int-of-nan.md).

**Options considered.**

1. Keep the trap, and add "converting NaN to `int`" to the accepted runtime
   failures as a pragmatic exception, like integer division by zero.
2. `int(x: float) -> int | None`. This is honest, but every float-to-int
   conversion would need a `None` check.
3. Keep the trap (as in 1) and also add `checked_int(x: float) -> int | None`,
   mirroring `//` and `checked_div`.

**Decision.** Option 1.

- `int(x: float) -> int` keeps its type and its current behaviour. It
  truncates toward zero. NaN traps with the existing message,
  `runtime error: can't convert `nan` to `int` at <file>:<line>:<col>`, and
  exits with the trap exit code. `±inf` and values outside the `int` range
  trap as `integer overflow`, as they do now.
- The accepted runtime failures become: integer overflow, stack exhaustion,
  running out of memory, and, **for now**, integer division by zero and
  converting NaN to `int`. Both are revisited together.
- `checked_int` is **not** added now. When an example converts floats that
  come from data and needs to handle NaN, add
  `checked_int(x: float) -> int | None`. It returns `None` for NaN, `±inf`
  and out-of-range values, and otherwise truncates like `int(x)`. Its name and
  shape are agreed here, so adding it then needs no new design.
- Nothing changes in the compiler or runtime. Only the docs change (the
  accepted-failure list in `decisions.md`, for the controller to record).

**Why.**

- *Consistency.* `decisions.md` (Numbers) already takes this path for a
  zero divisor: "a pragmatic exception … Revisit typed options later". NaN
  passes the bounds test at least as well. In Ouro it only comes from float
  arithmetic that has gone outside its range (`0.0 / 0.0`, `inf - inf`,
  `(-8.0) ** 0.5`), because float `/` and `**` follow IEEE (Decided
  overnight). The program has not kept running with a wrong answer. It
  stopped at the first point where the bad value had to become an `int`.
- *Minimalism.* No example converts a float to an `int`, and request 001
  came from the red team, not from an example. Option 3's `checked_int` is
  a built-in that nothing needs yet. Option 2 adds noise to every conversion
  to guard against a case no program has met.
- *Zero build cost.* Option 1 is what is already built.

**Cost of reversing.** Low. Adding `checked_int` later is purely additive.
Switching to option 2 changes `int`'s return type and would break every
float-to-int call site, but there are none in the examples today.

## JC-002: Format specs in f-strings

**Question.** Should f-strings support format specs (`f"{p:>4}"`), and if so,
which ones? About 30% of `examples/interest/main.ouro` and about 20 lines of
`examples/primes/main.ouro` are hand-written padding, zero-padding and
thousands grouping. See
[`control/requests/005-fstring-format-specs.md`](../control/requests/005-fstring-format-specs.md).

**Options considered.**

1. A fixed subset of Python's format-spec syntax, checked at compile time.
2. No specs. Add standard-library helpers instead (`pad_left`,
   `group_thousands`, …).
3. Specs dispatched through a per-type `Format` contract.

**Decision.** Option 1, cut down to exactly what the examples use plus what
the subset needs to hang together.

*The rule behind every detail:* **every spec Ouro accepts produces exactly the
text Python produces for the same value and spec.** Anything where Ouro's
output would differ from Python's, or that no example uses, is a compile
error. It is never reinterpreted.

### Syntax

Inside an f-string placeholder, the first `:` at bracket depth 0 ends the
expression and starts the spec, which runs up to the closing `}`. This is how
the lexer already splits them. The spec is literal text with this grammar:

```
spec  := [align] ["0"] [width] [","]
align := "<" | ">"
width := digit+        (no leading zero; the optional "0" before it is the zero flag)
```

- `<` left-aligns and `>` right-aligns within `width`, padding with spaces.
- `0` (int only) pads with zeros after the sign. It requires a `width` and
  can't be combined with an `align` or with `,`.
- `width` is the minimum number of characters, counted in **Unicode code
  points**, the same as `len(s: str)`. Text that is already at least `width`
  long is printed unchanged and never truncated. A width that doesn't fit in
  `int` is an error, worded like the error for an integer literal that is too
  large. Very large widths are an ordinary allocation, and running out of
  memory is already an accepted failure.
- `,` (int only) inserts a comma every three digits.
- An `align`, `0` or `width` on its own is enough. At least one part must be
  present.

Examples, all identical to Python:

| Placeholder | Value | Output |
|---|---|---|
| `{p:>4}` | `7` | `"   7"` |
| `{p:4}` | `7` | `"   7"` (numbers right-align by default) |
| `{s:6}` | `"ab"` | `"ab    "` (strings left-align by default) |
| `{s:>6}` | `"ab"` | `"    ab"` |
| `{pennies:02}` | `5` | `"05"` |
| `{n:04}` | `-5` | `"-005"` (sign first, then zeros) |
| `{n:,}` | `1234567` | `"1,234,567"` |
| `{n:,}` | `-1234567` | `"-1,234,567"` (the sign is not grouped) |
| `{n:>12,}` | `-1234567` | `"  -1,234,567"` |
| `{x:>6}` | `1.5` | `"   1.5"` (pads `str(x)`) |
| `{s:>3}` | `"héllo"` | `"héllo"` (5 code points, wider than 3, unchanged) |

### Which parts apply to which types

| Value type | `<` / `>` | width | `0` | `,` |
|---|---|---|---|---|
| `int` | yes | yes (default right) | yes | yes |
| `float` | yes | yes (default right) | no | no |
| `str` | yes | yes (default left) | no | no |
| anything else | no spec allowed | | | |

- On a `float`, the padded text is exactly what `str(x)` and an unformatted
  placeholder show (`1.0`, `1e+16`, `nan`, `inf`), which matches Python's
  `format(x, ">6")`.
- **`bool` takes no spec.** Python formats `f"{True:>6}"` as `"     1"`,
  because `bool` is an `int` in Python. Ouro would have to either copy that
  surprise or differ from Python, so it does neither. Write `{str(b):>6}`.
- **Optionals take no spec.** That includes `int | None`, `str | None` and
  `None` itself. Python raises at runtime for `None` with a spec. Ouro
  rejects it at compile time: narrow first (`if x is None: …`), or format the
  text (`{str(x):>4}`, which pads `"None"` like any string).
- **Distinct types (`record InvoiceId(str)`, formerly "newtypes") take no
  spec**, consistent with "printing a distinct type is an error that suggests
  `.value`" (Decided overnight). Records, enums, lists, tuples
  and `Date` already aren't valid in a placeholder, or are shown only in their
  fixed form. A spec on any of them is the "no spec for this type" error.
- An unformatted placeholder (`{x}`) is unchanged. It still accepts
  everything it accepts today, optionals included.

### Diagnostics

Every spec error is a compile error. Syntax errors come from the lexer or
parser, and type errors from the checker. The primary span covers the spec
text (from after the `:` to before the `}`), so the caret points into the
f-string, as for other f-string diagnostics. The wording follows the existing
style (lowercase, code in backticks, `= note:` lines for the fix):

- Unsupported syntax, such as `^`, a fill character, a sign, `#`,
  precision, a presentation type, `_`, `=`, or a nested `{…}`:
  `unsupported format spec `<spec>``, with
  `= note: Ouro supports `<` or `>`, a width, `0` for zero-padding, and `,` for thousands (e.g. `{n:>8,}`)`.
  Precision gets an extra note:
  `= note: precision (`.2f`) isn't supported yet; money is usually kept in integer cents`.
  A nested `{…}` (a width computed at runtime) gets
  `= note: the width must be a number written in the spec`.
- Empty spec (`{x:}`): `empty format spec; remove the `:``.
- `0` with an alignment or with `,`, or `0` without a width:
  ``0` (zero-padding) needs a width and can't be combined with `<`, `>` or `,``.
- Wrong type for a part:
  `format spec `,` needs an `int`, but this is `float``
  (likewise for `0`).
- No spec allowed for the type:
  `format specs don't apply to `int | None``, with
  `= note: check for `None` first, or format the text: `{str(x):>4}``.
  For `bool` the note is `= note: use `str(b)` to format `True`/`False``,
  and for a record that wraps a value it is `= note: format `.value` instead`.

The current blanket error ("format specifications … aren't supported") is
replaced by these.

### Out of scope

These are explicitly not included, and each is the "unsupported format spec"
error:

- `^` (centring) and custom fill characters (`{x:*>8}`).
- Sign options (`+`, `-`, space), `#`, `_` grouping and `=` alignment.
- Precision and presentation types (`.2f`, `e`, `%`, `x`, `b`, `d`, `s`).
  When a float example needs precision, follow Python exactly: `.Nf`
  rounds the exact binary value half to even, as Python and Rust's `{:.N}`
  both do. Note that a bare `.N` is Python's `g`-style, not fixed.
- Widths computed at runtime (`{x:>{w}}`).
- Conversions (`!r`, `!s`) and the `=` debug form (`{x=}`).
- Format specs anywhere except f-strings. There is no `format()` built-in
  and no spec argument to `str()`.
- Per-type extensibility (option 3). A fixed subset doesn't block it later.

### Tooling

The formatter keeps the spec text exactly as written. The tree-sitter grammar
treats the spec as its own token inside the f-string interpolation, so the
parity test covers it. Per `v1.md`, a feature is done only when the grammar,
formatter and language server support it.

### Examples to update once built

- `examples/primes`: `right_align`, `spaces` and `width_of` are replaced by
  `f"{p:>4}"`.
- `examples/interest`: `money` becomes `"$" + f"{cents // 100:,}.{cents % 100:02}"`
  (sign handled as now). Columns become `f"{year:>4}{money(d):>14}…"`, and
  headings `f"{'Year':>4}…"`. `three_digits`, `with_commas`, `commas_width`,
  `money_width`, `money_column`, `int_column` and `text_column` go away.

**Why.**

- *Static checking* (`decisions.md`, Core principle). Every spec is fixed
  text, checked at compile time against a statically known type, so a spec
  can't fail at runtime. That is also why optionals, `bool` and computed
  widths are excluded.
- *Python readability* (`design.md`). `f"{p:>4}"` and `f"{n:,}"` are what a
  Python programmer reaches for first. The "identical to Python or rejected"
  rule means a Python reader never has to learn a second meaning for a spec
  they recognise.
- *Strongly minimal.* Every accepted part is used by an example: `>` and
  width (both examples), `0` (`{pennies:02}`, `three_digits`), and `,`
  (`with_commas`). `<` is included only because width without an alignment
  already left-aligns strings (Python's default), so `<` just spells that
  default out. Precision, `^`, fill characters and float grouping have no
  example and are left out. Option 2 would add four or more built-in names to
  cover the same needs and keep the call sites verbose. Option 3 needs the
  contract and codec story, which isn't settled.

**Cost of reversing.** Moderate, because it is syntax. Removing specs would
mean rewriting every spec'd placeholder into helper calls (a mechanical
change). Widening the subset (adding `.Nf`, `^`, fill) is purely additive,
because everything outside the subset is a compile error today.

## JC-003: `str * int` repetition

> **Superseded by JC-018** (request 035, `examples/grades`): `str * int` and
> `int * str` are built. The text below is kept as the record of the
> original call.

**Question.** Request 004 asked for `len(s: str)`, which is decided and built,
and for `str * int` / `int * str` repetition (Python's `" " * n`), which was
deferred to be decided together with format specs, because both serve the
same need: padding. See
[`control/requests/004-string-length-and-repetition.md`](../control/requests/004-string-length-and-repetition.md).

**Options considered.**

1. Add `str * int` and `int * str` with Python's semantics (a negative count
   gives `""`).
2. Add a named function instead (for example `repeat(s, n)`).
3. Don't add repetition now. Revisit when an example needs it.

**Decision.** Option 3. `*` stays `int * int` and `float * float` only.
`"ab" * 3` and `3 * "ab"` remain type errors. The checker's existing mismatch
message for `*` gets one extra note when one operand is `str` and the other is
`int`:
`= note: string repetition isn't supported; to pad text, use a format spec such as `{s:>10}``.
That note is the only change. If an example later needs repetition for
something a fixed-width spec can't do (a width computed at runtime, a rule of
`-` characters as long as a heading), add option 1 with Python's semantics:
a negative or zero count gives `""`, and a result too large is out of memory.

**Why.**

- *Strongly minimal* (the instruction never to add a feature no example
  needs). Every use of `spaces(...)` in `examples/primes` and
  `examples/interest` pads to a fixed column width that is written in the
  source, and JC-002's `{x:>N}` covers all of them. After JC-002, no example
  needs repetition. The controller's triage of request 004 says the same:
  "if 005 lands, `s * n` is mostly unnecessary. Minimal language wins the
  tie."
- *Fewer new ideas.* Repetition would overload `*` across types for the
  first time. Today arithmetic operators never mix types (`decisions.md`:
  no implicit mixing of `int` and `float`), and `+` on `str` and on lists is
  same-type concatenation. Keeping `*` same-type preserves that pattern until
  there is a reason to break it.
- Recursion (`spaces` in the examples) still works for the rare
  computed-width case.

**Cost of reversing.** Very low. Adding `str * int` later is purely additive
(a checker rule and a runtime helper), and no existing program changes
meaning.

## JC-004: Membership test (`x in xs`), `any` and `all`

**Question.** Should Ouro have a membership test, and are `any`/`all` needed?
`examples/life` wrote `len([1 for pos in alive if pos == (r, c)]) > 0`. See
[`control/requests/010-in-operator.md`](../control/requests/010-in-operator.md)
and
[`control/requests/013-in-diagnostic-misleading.md`](../control/requests/013-in-diagnostic-misleading.md).

**Options considered.**

1. An operator, `x in xs` and `x not in xs`, on lists whose element type is `Eq`.
2. A built-in function `contains(xs, x)`. `decisions.md` (Equality) already
   uses `def contains[T: Eq](xs: list[T], x: T) -> bool` as its example of an
   `Eq` bound.
3. Add `in` plus `any`/`all`.
4. Add nothing.

**Decision.** Option 1. `any` and `all` are **not** added.

- **Syntax.** `a in b` and `a not in b` are binary operators at the comparison
  level, the same level as `==`, `<` and `is`. The left operand is an
  arithmetic-level expression (so `(r, c) in alive` and `n + 1 in xs` work).
  Comparison operators do not chain: `a in b == c` is a compile error asking
  for parentheses. `not in` is two tokens parsed as one operator
  (`not` followed by `in` after an operand). It works inside conditional
  expressions and comprehension filters (`1 if (r, c) in alive else 0`,
  `[x for x in xs if x not in ys]`). The comprehension clause
  `for <pattern> in <expr>` is unchanged: its `in` belongs to the clause, and
  the `<expr>` after it is parsed as an ordinary expression, so a membership
  test there needs parentheses.
- **Types.** The right operand must be `list[T]`. The left operand must have
  type `T`, with the same rules as `==` between `T` and `T` (no implicit
  `int`/`float` mixing; `None in xs` is fine when `T` is `X | None`). `T` must
  be `Eq`. The result is `bool`. It is O(n), using `==` on `T` for each
  element in order, and never fails at runtime.
- **Errors** (compile time, existing wording style):
  - `T` not `Eq` (including `float`, function values, contract values):
    `` `in` needs an `Eq` element type, but `list[float]` isn't `Eq` ``, with
    the existing note about why the type isn't `Eq`.
  - Right operand isn't a list: `` `in` needs a list on the right, found `str` ``.
    There is no substring test, so for `str` add
    `= note: substring tests aren't supported`.
  - Left type doesn't match the element type: the usual mismatch message, as
    for `==`.
- **Request 013.** The misleading `expected `else`` error disappears, because
  `in` now parses as an operator in that position. The remaining diagnostic
  case is `in` where an operator can't go (for example a bare `in` with no left
  operand, or after a chained comparison), which should name `in` itself
  rather than complain about a missing `else`.
- **`any`/`all`: not added.** Nothing needs them. `any([...])` is
  `True in [...]`, and `all([...])` is `False not in [...]`. A filtered
  count, `len([... if ...]) > 0`, still works. Add them when an example needs
  a predicate test that `in` plus a comprehension reads badly for.
- **Out of scope.** Substring tests (`"a" in s`), `in` on tuples, and
  membership over anything but `list`. Dictionaries and sets aren't in the
  language yet; when they arrive, `in` extends to them with key lookup, and
  `Hash` is needed.

**Why.**

- *Python readability* (`design.md`). `x in xs` is the first thing a Python
  reader writes, and the request's wanted code is exactly it. It already costs
  Ouro a confusing diagnostic (013) because people try it.
- *Consistency.* `in` is already a keyword in comprehensions, and `Eq`
  bounds are already decided. The operator only applies `==` across a list,
  so it adds no new type-system idea. It keeps the "no `Eq`, no comparison"
  rule intact (Core principle: no runtime crash).
- *Why not `contains`.* It would need generic built-in machinery and a name
  to learn, while still not matching what Python programmers write. The
  operator's one cost is parser, formatter, tree-sitter grammar and language
  server work (`v1.md`: a feature isn't done without all three), and that is
  small and mechanical.
- *Why not `any`/`all`.* The minimalism rule: no example needs them.

**Cost of reversing.** Low. Removing `in` means rewriting the few call sites
to comprehensions. Adding `any`/`all` later is purely additive.

## JC-005: Joining strings

**Question.** How does a program turn a `list[str]` into one string? `life`
wrote two recursive functions to concatenate a character at a time. See
[`control/requests/011-str-join.md`](../control/requests/011-str-join.md).

**Options considered.**

1. A built-in function `join(parts: list[str], sep: str) -> str`.
2. A method on `str` (`sep.join(parts)`, as in Python). Ouro has methods only
   on user records.
3. A function with a default separator, `join(parts, sep="")`.
4. Nothing; keep recursion.

**Decision.** Option 1.

- **Signature.** `join(parts: list[str], sep: str) -> str`. Both arguments are
  required, positional or by name (`parts`, `sep`). `join(["a", "b"], ", ")`
  is `"a, b"`. `join([], ", ")` is `""`. A single element comes back unchanged.
  `sep` may be `""`. The result's length is the sum of the parts plus
  `sep` between them (too large is the existing out-of-memory failure).
- **Types.** `parts` must be `list[str]`. Elements are not converted
  (`join([1, 2], ",")` is a type error; the note says to use
  `[str(x) for x in xs]`). It can't fail at runtime.
- **Implementation.** Iterative, with one allocation. It must not recurse, so
  long lists don't hit stack exhaustion.
- **Name.** `join` becomes a built-in name. Under the no-shadowing rule, user
  code that defines `join` or binds a variable of that name will now be an
  error. The controller should check the examples and the stdlib for such
  uses first.
- **Out of scope.** `split`, `strip`, other `str` methods, and methods on
  built-in types in general. Revisit if several string operations pile up. The
  question then is whether built-in types get methods or a `str` module.

**Why.**

- *Fewest new ideas.* The built-ins are all functions (`len`, `sum`, `replace`,
  `range`). A `str` method would introduce methods on built-in types, which
  nothing decides yet, for one function.
- *Argument order.* `join(rows, "\n")` reads "join rows with newline" and keeps
  the list first, like `sum(xs)`. Python's `sep.join(xs)` order only makes
  sense as a method.
- *No default separator.* Python's `"".join` writes the empty separator
  explicitly. Writing `join(parts, "")` costs three characters and avoids
  asking whether Ouro function parameters have defaults. That feature isn't
  decided for functions (records only, per `decisions.md`).
- *Need.* Any program that renders a list needs it (`life`'s `row_text` and
  `grid_text` collapse to a comprehension and two `join` calls). Recursion is
  also a stack-depth risk the principle warns about.

`life` becomes:
`def grid_text(grid): return join([join(["#" if x == 1 else "." for x in row], "") for row in grid], "\n")`.

**Cost of reversing.** Low. Moving to a method later would keep `join` as an
alias or rewrite a few call sites.

## JC-006: A `for` statement for effects

**Question.** Should Ouro add `for x in xs:` as a statement, to run effects
once per item? `life` couldn't print rows one by one. See
[`control/requests/012-for-loop-for-effects.md`](../control/requests/012-for-loop-for-effects.md).

**Options considered.**

1. Add `for pattern in list:` with an effect-only body (no `break`,
   `continue`, or assignment out of the loop).
2. Add a `print_lines(lines)` helper.
3. Don't add either. Use `join` (JC-005) and one `print`; use tail recursion
   for anything else.

**Decision.** Option 3. `decisions.md` stays as it is: "no `while`, and no `for`
statement. Iteration is recursion plus list comprehensions."

- **What users write.** Text for several items: `print(join(lines, "\n"))`.
  Per-item effects that aren't text: a tail-recursive function over the list
  (`match xs: case [first, *rest]: ...; return each(rest)`), which compiles to
  a loop.
- **No `print_lines`.** `print(join(lines, "\n"))` is one line and adds no
  name.
- **Revisit trigger.** The first example that does per-item effects (writes
  or network calls in a v1 action, over a list) where the recursive form reads
  badly. Then add option 1, with this shape already agreed: `for <pattern>
  in <list-expr>:` followed by a block of statements. It binds the pattern only
  inside the block. The block can't `return`, `break`, or `continue`, and a
  `Result` call in the body must be handled by its own `except`. Its value
  is `None`. It can't build a value (that's what comprehensions are for), so it
  is not a general loop.

**Why.**

- *Documented decision.* The no-`for` choice was deliberate: values are
  immutable, so a loop that produces a value is a comprehension. The only
  thing a `for` statement adds is effects. Effects are untracked for now
  (`decisions.md`, Effects), and no example loops for effects once `join`
  exists. A `for` statement would be the first statement that exists only for
  effects, and it would sit awkwardly with the effects question deferred
  until after v1.
- *Minimalism.* The need in `life` is text rendering, which JC-005 answers.
  The request itself says request 011 covers the common case.
- *Cost of waiting.* Zero today. Tail recursion handles the rare case and does
  not hit stack limits.

**Cost of reversing.** Low. Adding the statement later is additive and
changes no existing program.

## JC-007: Defaults for optional values and indexing

**Question.** `grid[row]` and `cells[col]` are `T | None`, and "use this or a
default" took eight lines in `life`. Is anything beyond `except` needed? See
[`control/requests/014-optional-default-for-index.md`](../control/requests/014-optional-default-for-index.md).

**Options considered.**

1. Nothing beyond the Proposed `except` on `T | None`.
2. A function `get(xs, i, default)`.
3. A default operator (`xs[i] or 0`, `??`, `else`).

**Decision.** Option 1. Nothing is added.

`"""` is now lexed for record and field docstrings only (OURO-13). The
string-literal question is still as decided.

- **What the user writes.** With `except` (being built now), `cell` in `life`
  is:

  ```python
  def cell(grid: list[list[int]], row: int, col: int) -> int:
      cells = grid[row] except: return 0
      value = cells[col] except: return 0
      return value
  ```

  Five lines instead of eleven, no nesting, and the same compile-time
  narrowing. `examples/life` should be updated to this once `except` on
  optionals lands.
- **Rejected spellings.** `x or default` on a non-`bool` stays a type error
  (Python's truthiness meaning isn't adopted). `xs.get(i, d)` has no method
  to live on. No `??`.
- **Revisit trigger.** If examples keep writing `v = e except: return d` as
  the entire body of a function, or the "use a default" pattern shows up outside
  of `return`-style exits (for example, inside an expression, where `except`
  can't go), add `default(opt, fallback)`, a function
  `default[T](x: T | None, fallback: T) -> T`. Its name and shape are agreed
  here. It evaluates `fallback` eagerly (so it is for cheap values). It is purely
  additive.

**Why.**

- *`except` already covers it acceptably.* Two lines of `except` replace the
  `is None` ceremony, and the early return reads naturally.
  `decisions.md` records that `except` also applies to `T | None`.
- *Minimalism.* Adding a second way to unwrap an option, one a Python
  reader would misread (`or`), is a new idea. No example needs it yet.
- *Static checking.* Spelled out with `except`, the absent case is visible at
  the use site. A silent default could hide a bug (an off-by-one index
  quietly becoming `0`), which fits the core principle less well than an
  explicit `except:`.

**Cost of reversing.** Very low. `default(...)` or an operator is additive.

## JC-008: Implicit concatenation of adjacent string literals

**Question.** Python joins adjacent literals (`"a" "b"` is `"ab"`), which is
how long strings and f-strings get wrapped across lines. Ouro rejects it with
`expected ',' or ')' in the argument list, found a string`. Should it be
accepted? See
[`control/requests/018-implicit-string-concatenation.md`](../control/requests/018-implicit-string-concatenation.md).

**Options considered.**

1. Not adding it. Wrap with `+`, which already works on `str`.
2. Python-style implicit concatenation of adjacent literals, including
   f-strings.
3. Implicit concatenation, but only across a line break inside parentheses.

**Decision.** Option 1. Nothing is added; the current error stays.

- **What the user writes.** Inside the call's parentheses a line break is
  already free, so:

  ```python
  print(
      f"  {date}  debit {debit}, " +
      f"credit {credit}: {cents}"
  )
  ```

  or, for a long message, named locals as the ledger example already does.
- **Diagnostic.** The parse error for a string directly after a string
  should say what to do. Suggested wording: `adjacent string literals are not
  joined; use '+' (or put a ',' between list or argument items)`. This is a
  message tweak only, and is optional for the builder.
- **Revisit trigger.** None expected. If `+` chains of literals become
  common enough to read badly, reconsider option 2 restricted to literals on
  separate lines inside brackets (option 3).

**Why.**

- *Minimalism.* `+` on `str` covers the need with no new rule. Implicit
  concatenation is a second spelling for the same thing.
- *Static checking.* Python's known hazard is a missing comma in a list of
  strings silently merging two items. Ouro's typing does not remove it:
  `["a" "b"]` would still type-check as a valid `list[str]` with one item.
  Only a rejected parse catches it, and today it is rejected.
- *Cost of waiting.* One extra `+` and trailing operator per wrapped line.

**Cost of reversing.** Low. Accepting adjacent literals later is a pure
lexer/parser addition and changes the meaning of no existing program, since
those programs currently do not parse.

## JC-009: Building a known-good `Date`

**Question.** `Date.of(y, m, d)` returns `Date | None`, so a program that
writes down five fixed dates seems to need an `is None` check that can never
fire. How should a literal date become a plain `Date`? See
[`control/requests/019-checked-date-literals.md`](../control/requests/019-checked-date-literals.md).

**Options considered.**

1. Nothing: use `except` on each date.
2. Compile-time folding: `Date.of` with three integer-literal arguments is
   checked by the compiler and has type `Date`.
3. A date literal syntax (for example `d"2026-02-14"`).
4. A trapping constructor (for example `Date.unchecked(...)`).

**Decision.** Option 1. Nothing is added.

- **What the user writes.** `except` on `T | None` already exists, one line
  per date, and the block form can report the failure:

  ```python
  feb_10 = Date.of(2026, 2, 10) except: return
  feb_14 = Date.of(2026, 2, 14) except:
      print("bad date")
      return
  ```

  This replaces the combined `if a is None or b is None or ...:` check in
  `examples/ledger/main.ouro` with one short line per date, and each name is
  narrowed to `Date` immediately. The enclosing function must be able to exit
  (`-> None` for `main` is fine), which is true of any scenario or test
  function.
- **Rejected.** Option 4: a trapping constructor puts a trap on a path where
  the data, not bounds, is wrong, and `decisions.md` (Core principle) allows
  traps only for data outside designed bounds. Option 3: new literal syntax
  in the lexer, for a type that only one example uses.
- **Revisit trigger.** If examples keep writing `d = Date.of(<three int
  literals>) except: return` (say, three or more files), add option 2. Its
  shape is agreed here: when all three arguments are integer literals,
  `Date.of(...)` has type `Date` and an invalid date (`Date.of(2026, 2, 30)`)
  is a compile-time error pointing at the call. With any non-literal argument
  it keeps returning `Date | None`. No new syntax. This is the "literal-aware
  typing" route `decisions.md` already names for integer division, and it is
  purely additive.

**Why.**

- *`except` covers it acceptably.* It is the same answer as JC-007: a
  checked value unwrapped with one line, and the failure case stays visible
  at the use site.
- *Minimalism.* Folding makes one call expression have two types depending on
  whether its arguments are literals, which is a real new idea in the type
  checker. One example does not justify it.
- *Static checking.* Nothing is weakened: no new trap, and the `Date | None`
  type stays honest for computed dates.

**Cost of reversing.** Very low. Folding is additive: programs that already
use `except` keep working, because `except` on a value that cannot be `None`
would then be the only thing to relax (accept or warn, builder's choice at
that time).

## JC-010: Taking a `str` apart

**Question.** A `str` can be built, compared, `len`'d, printed, joined (JC-005)
and formatted, but not taken apart: no indexing, slicing, `split`, `chars`, or
parsing (`int("42")`). See
[`control/requests/020-string-characters.md`](../control/requests/020-string-characters.md).
`decisions.md` only says (Proposed) that `int("...")` returns `int | None` or
a `Result`.

**Options considered.**

1. Add nothing now. Record the agreed shape for when an example needs it.
2. Add `text[i]` and `text[i:j]` on `str` (new indexing and slice syntax),
   plus `split` and `int(s)`.
3. Add a small set of built-in functions: `chars(s) -> list[str]`,
   `split(s, sep) -> list[str]`, `int(s) -> int | None`.

**Decision.** Option 1. Nothing is added.

- **What the user writes.** `examples/calc` already builds its trees in code,
  and no other example reads text. A program that needs to read text has no
  way to do it yet, and that is accepted until an example needs it.
- **Rejected.** Option 2: slice syntax is a new syntactic idea, and `str`
  indexing would be a second indexing rule beside `xs[i]`. Option 3 now: no
  example uses it, and `int(s)` overloads `int` so the same name returns `int`
  for a `float` and `int | None` for a `str`.
- **Revisit trigger.** The first example that parses text (a tokenizer, a CSV
  line, a command). Add then, as built-in functions, in this shape and no
  more:
  - `chars(s: str) -> list[str]`: one single-code-point `str` per Unicode code
    point, as `len` counts them. `chars("") == []`. Indexing is then the
    existing `xs[i]`, which is `str | None` and `None` when out of range or
    negative (the list-indexing rule). No `str` indexing and no slice syntax.
  - `split(s: str, sep: str) -> list[str]`: Python's `s.split(sep)` for
    non-empty `sep`. An empty `sep` is a compile-time error when it is a
    literal; a non-literal empty `sep` returns `chars(s)`, so nothing traps.
    `split("", ",")` is `[""]`.
  - `parse_int(s: str) -> int | None`, a new name rather than overloading
    `int`: an optional `-` or `+`, then one or more ASCII digits, nothing
    else (no spaces, no `_`). Out of the `int` range is `None`, not a trap.
    This refines the Proposed `int("...")` line in `decisions.md`, which
    should be updated to say `parse_int`.
  - A `Result`-returning parse is not added. `except` covers the failure.

**Why.**

- *Minimalism.* No example needs it. Reusing list indexing through `chars`
  avoids a second indexing rule and any slice syntax.
- *Static checking.* Everything that can fail returns `T | None`; nothing
  traps. Code points match `len` (the one existing string-length rule).
- *Consistency.* Built-ins are functions (`len`, `join`, `checked_*`), and
  methods exist only on user records.

**Cost of reversing.** Very low. Adding the three functions is additive and
only claims the names `chars`, `split` and `parse_int`.

## JC-011: `T | None` into `Result[T, E]`

**Question.** `checked_add` and friends return `int | None`, while `calc`'s
`eval` returns `Result[int, EvalError]`. Converting at the call site takes
three lines and a throwaway name per case. See
[`control/requests/021-option-to-result.md`](../control/requests/021-option-to-result.md).

**Options considered.**

1. Add nothing; use `except` on the optional.
2. A built-in generic function `ok_or(opt: T | None, err: E) -> Result[T, E]`.
3. A method-style `opt.ok_or(err)` or an `or_else` operator.

**Decision.** Option 1. Nothing is added.

- **What the user writes.**

  ```python
  total = checked_add(a, b) except: return Err(EvalError.Overflow)
  return Ok(total)
  ```

  The block form of `except` (JC-007, JC-009) puts the `return` on the same
  line, so it is two lines per operator, not three, with the failure case
  visible at the use site. A `match` on the optional is the long form.
- **Rejected.** Option 3: methods exist only on user records, and `or_else`
  is a new operator and a new precedence level. Option 2 is the usual bridge
  and is sound, but it is a generic built-in used in one example, and `err`
  would be evaluated even on success.
- **Revisit trigger.** When two or more examples write the same
  `x = f(...) except: return Err(E)` then `return Ok(x)` pair, add
  `ok_or(opt: T | None, err: E) -> Result[T, E]` as a built-in function:
  `Some`-less (an optional holding a value gives `Ok(value)`, `None` gives
  `Err(err)`), `err` evaluated eagerly, no new syntax. It is additive.

**Why.**

- *Minimalism.* `except` on optionals already exists and says the same thing;
  a second way to do it is a new idea for a two-line saving.
- *Static checking.* No effect either way.
- *Consistency.* Same answer as JC-007 and JC-009: unwrap with `except` and
  keep the failure case in view.

**Cost of reversing.** Very low. `ok_or` is additive, and existing `except`
code keeps working.

## JC-012: One catalog for every contract

**Question.** `examples/orders` repeats the ledger's catalog code
(`has_id`, `first_duplicate`, `build_catalog`, `rule_ids`, `DuplicateRuleId`,
about 40 lines) for its `PricingRule` contract. A contract cannot be a type
parameter, and there is no bound like "any contract with `id: str`", so
`Catalog[C]` cannot be written once. See
[`control/requests/024-catalog-generic-over-contract.md`](../control/requests/024-catalog-generic-over-contract.md).

**Options considered.**

1. Add nothing; share the id logic as a plain function over `list[str]`.
2. Contracts as type parameters, with field bounds (`C: Contract with id`).
3. A compiler-known stdlib `Catalog[C]`.

**Decision.** Option 1. No language feature is added.

- **What the user writes.** The duplicate check only needs the ids, so it
  takes strings, not rules. It is written once in a shared module (the
  platform's, e.g. next to `DuplicateRuleId`) and needs no generics:

  ```python
  def first_duplicate_id(ids: list[str]) -> str | None:
      match ids:
          case []:
              return None
          case [first, *rest]:
              if first in rest:   # JC-004; or len([...]) > 0 until it lands
                  return first
              return first_duplicate_id(rest)
  ```

  Each catalog then keeps only its own record and two short functions:

  ```python
  record PricingCatalog:
      private rules: list[PricingRule]

  def build_catalog(rules: list[PricingRule]) -> Result[PricingCatalog, DuplicateRuleId]:
      dup = first_duplicate_id([r.id for r in rules])
      if dup is not None:
          return Err(DuplicateRuleId(id=dup))
      return Ok(PricingCatalog(rules=rules))
  ```

  That is about 10 lines per contract instead of 40. `rule_ids` and `find_rule`
  stay per catalog (one line each). Existing generics already cover the
  other shape: `record PostingCatalog[S]` and `PostingDescriptor[S]` pair an
  `id` with a callable value, and a `record Keyed[T]: id: str; value: T` with
  `build_catalog[T](items: list[Keyed[T]])` works today for any contract that
  is wrapped as a descriptor. Neither needs a bound.
- **Rejected.** Option 2 is a new kind of type parameter plus structural
  bounds on contract fields, a larger idea than the 10 lines it saves, and
  it pulls toward macros and library-defined forms, which are after v1.
  Option 3 makes the compiler know a library concept, which `v1.md` M3
  deliberately avoids (the compiler "does not treat any type name as
  special"). v1 also says a catalog spanning unrelated source types comes
  later, which is the same question.
- **Revisit trigger.** A third contract needs a catalog, or catalogs gain
  behavior beyond build, enumerate and look up (dispatch, async, M6 actions
  using the same path) such that per-contract copies would diverge. Then do
  it as library-defined declarations (v1 later candidate): a catalog
  declaration form generic over a contract that declares `id: str`, with no
  compiler special case. Agreed shape then: one `Catalog[C]` written in
  Ouro, `C` bounded by "contract with a required `id: str`", construction
  through a `build_catalog` returning `Result[Catalog[C], DuplicateRuleId]`.

**Why.**

- *Minimalism.* Nothing new; the remaining duplication is a record and a
  ten-line function, and it falls from 40 lines to about 10 by moving logic
  to where it is already expressible.
- *Static checking.* No loss. Each catalog stays precisely typed, and the
  id check cannot be skipped because `build_catalog` is the only constructor
  (`private` field).
- *Consistency.* Catalogs stay ordinary app/platform Ouro code, as `v1.md`
  says, with no registration magic and no compiler-known library types.

**Cost of reversing.** Low. A generic `Catalog[C]` is additive; per-contract
catalogs migrate by changing their type to the shared one and deleting the
local `build_catalog`.

## JC-013: Trimming whitespace from a `str`

**Question.** `parse_int(" 5")` is `None` (JC-010: no spaces), and a `str`
cannot be trimmed: with no indexing or slicing, a hand-written `strip` is not
possible. `examples/report` has to skip `east,gadget, 5,1999` as "not a whole
number". Should `strip` be added, and what about `lstrip`/`rstrip`? See
`control/requests/030-strip-whitespace.md` (on the 028 branch).

**Options considered.**

1. Not adding it. Data with padded fields is rejected.
2. `strip(s: str) -> str` only.
3. `strip`, `lstrip` and `rstrip`.

**Decision.** Option 2. Add one built-in function, `strip`.

- **Signature.** `strip(s: str) -> str`: a built-in function (not a method),
  like `split` and `chars`. It removes leading and trailing whitespace and
  returns the rest. `strip("") == ""`, `strip("   ") == ""`, and a `str`
  with no outer whitespace is returned unchanged. It never fails.
- **Which whitespace.** Characters with the Unicode `White_Space` property
  (space, `\t`, `\n`, `\v`, `\f`, `\r`, U+0085, U+00A0, U+2000..U+200A, U+2028,
  U+2029, U+3000, and so on). This is what Rust's `trim` uses and what Python
  strips, except that Python also strips the four ASCII separators
  U+001C..U+001F; Ouro does not. Inner whitespace is never touched. Document
  that sentence in the built-ins list.
- **What the user writes.**

  ```python
  units = parse_int(strip(units_text)) except:
      return Err(f"units is not a whole number: '{units_text}'")
  ```

  `examples/report` then accepts `east,gadget, 5,1999` and drops its skipped
  line (the expected output changes; the builder updates the golden).
  `parse_int` stays strict (JC-010), so tolerance is an explicit call, not
  a hidden rule.
- **Not added.** `lstrip` and `rstrip`: no example trims one side only.
  `strip` of a `split` result is the whole need. Add them (same signature
  and whitespace set) the day an example needs one side, for example
  preserving trailing text while trimming leading indentation.
- **Revisit trigger.** An example that trims one side, or that trims a
  chosen character set (`strip(s, chars)`, which is a different function,
  not an overload).

**Why.**

- *Minimalism.* One function, one meaning, and nothing else of it is
  needed by an example. It has no new syntax or type rule.
- *Static checking.* Total function, no `None`, no trap.
- *Consistency.* Same shape as `split`/`chars`/`parse_int` (JC-010), and
  `parse_int` is not loosened.

**Cost of reversing.** Low. It is an additive built-in. Removing it would
break only programs that call it.

## JC-014: Sorting and grouping

**Question.** `examples/report` totals per region and per product, listed
alphabetically. With no `sorted`, no `dict`, and no list `sort`, `add_to` walks
a `list[Total]` and inserts at the sorted position. Add `sorted`, a keyed
sort, or a map? See `control/requests/031-sort-and-group-by.md` (on the 028
branch).

**Options considered.**

1. Not adding anything. Keep the ordered-insert helper.
2. `sorted(xs: list[T]) -> list[T]` for `T` with built-in ordering (`int`,
   `float`, `str`, `Date`).
3. `sorted(xs, key=...)`, which needs first-class functions and lambdas.
4. A `dict`/`map` type for grouping.

**Decision.** Option 1. Nothing is added.

- **What the user writes.** What `examples/report` already does:
  one recursive `add_to` that updates the matching entry or inserts at the
  sorted position, and keeps the list ordered as it goes. About 12 lines,
  quadratic, which is fine for report-sized data and is the same shape for any
  record key that is a `str`, `int` or `Date`. Printing is then a plain
  list comprehension.
- **Why option 2 does not help here.** `sorted` only orders scalars. The
  report's data is `Total` records (records have no ordering, per
  decisions.md), and a `sorted(names)` would still need dedupe and a lookup
  per name, with no map to do either. It would replace 12 lines with a
  longer program, so it does not meet the bar of removing a real cost.
- **Rejected.** Option 3: it needs general function values and lambdas, which
  decisions.md says wait "until a concrete example needs them"; that is a
  new feature family (types, closures, generics over callables), not a
  sort. Option 4: a new collection type with `Hash`/`Eq` bounds, indexing
  rules and iteration order questions, for a quadratic cost nobody has
  measured.
- **Revisit trigger.** Either (a) an example needs a sort by a record
  field or needs real keyed lookup over data too large for a list scan, in
  which case decide function values and `Map[K, V]` (requiring `Hash`) together;
  or (b) an example sorts plain scalars with no grouping, in which case add
  option 2. If `sorted` lands, agreed shape: `sorted[T: Ord](xs: list[T]) ->
  list[T]`, ascending, stable (equal elements keep their order, which is
  unobservable for scalars but fixes the rule for later), a new list (inputs
  are immutable). `str` orders by code point, as `<` does. For `float`,
  `NaN` has no place in `<`, so either exclude `float` or sort NaN last, never
  trap; prefer excluding `float` until an example needs it, consistent with
  `float` not being `Eq`.

**Why.**

- *Minimalism.* The need is already met by a short function in the
  example. The only shapes that would materially help (keyed sort,
  map) are large new ideas, and the small one (`sorted` on scalars) does
  not help.
- *Static checking.* No loss; no new failure modes. Deferring avoids having
  to decide NaN ordering now.
- *Cost of waiting.* A dozen lines per grouping, and quadratic time.

**Cost of reversing.** Low. All options are additive built-ins or types.

## JC-015: Multi-line string literals

**Question.** With no file I/O, a text-processing program holds its input in
a string constant. `examples/report` writes it as a parenthesised chain of
`"...\n"` literals joined by `+`, with a hand-written `\n` and a different last
line. Should triple-quoted `"""..."""` be added? See
`control/requests/032-multiline-string-literal.md` (on the 028 branch).

**Options considered.**

1. Not adding it. Write the data as a list of lines and `join` it.
2. Python-style `"""..."""` (and `f"""..."""`), with Python's rules.
3. A triple-quoted form with automatic indentation stripping.

**Decision.** Option 1. Nothing is added.

- **What the user writes.** `join` (JC-005) already joins lines with a
  separator, so the data is one literal per line, with no `\n` and no
  special last line:

  ```python
  DATA = join(
      [
          "north,widget,10,250",
          "south,gadget,3,1999",
          "west,widget,20,240",
      ],
      "\n",
  )
  ```

  A blank line is `""`. This is at least as readable as the `+` chain, and
  it keeps JC-008 (no implicit concatenation) intact. If module constants
  cannot call built-ins today, the builder should flag that as a bug in the
  constant rules rather than add a literal form to work around it.
- **Rejected.** Option 2 adds a lexer mode, a rule for a newline inside a
  literal (the lexer is indentation-aware, so lines inside it must not
  produce `INDENT`/`DEDENT`), f-string variants with nested `{}` across
  lines, formatter and tree-sitter rules, and the question of what the
  indentation inside the literal means. Option 3 is worse: Python deliberately
  has no automatic dedent, and a half-dedent rule is a new idea.
- **Revisit trigger.** A second example that embeds multi-line text, or one
  with long prose (usage text, templates) where a list of lines reads
  worse. Add then, as Python's `"""` and no more: the body is
  taken exactly as written (no dedent, the leading newline after the opening
  quotes is kept), `\n` is the newline, `\r\n` in the source is normalised
  to `\n`, the same escapes as `"..."`, an unescaped `"` is fine unless it makes
  three in a row, and an unterminated literal is an error at the opening
  quotes. `f"""` takes the JC-002 `{}` rules unchanged, `{{`/`}}` for braces.
  Formatter: leave the literal's bytes untouched. Tree-sitter: one
  external scanner token for the body.

**Why.**

- *Minimalism.* `join` of a list already covers the need and is one
  fewer lexical mode.
- *Static checking.* Unaffected either way.
- *Consistency.* Keeps one way to build text (`"..."`, `+`, `join`) and the
  lexer free of a context where newlines and indentation are inert.

**Cost of reversing.** Low to medium. Accepting `"""` later changes the meaning of no
existing program (`""" ` currently parses as `""` then a string and fails),
but it touches the lexer, formatter and tree-sitter grammar.

## JC-016: Ranking records by a field (request 033)

**Question.** `examples/grades` ranks `Student` records by average
descending, ties by name, with a hand-written insertion sort (`ranks_before`,
`insert`, `rank`, about 22 lines). Request 033 asks for
`sorted(students, key=lambda s: (-s.total, s.name))`. Does this fire JC-014's
revisit trigger (a), and is the follow-up in scope for a judgment call? See
[`control/requests/033-grades-ranking.md`](../control/requests/033-grades-ranking.md).

**Options considered.**

1. Add nothing. The hand-written insertion sort stays in the examples.
2. Scalar `sorted[T: Ord](xs: list[T]) -> list[T]` (JC-014's option 2).
3. Named functions as values, no lambdas and no closures:
   `sorted(xs, key=student_key)` where `student_key(s: Student) -> K`, with
   `K: Ord` and tuples of `Ord` types being `Ord`. This is a small function
   type (`fn(T) -> K`) plus a `sorted` built-in that takes one.
4. Full first-class functions and lambdas (closures, function types in
   records and lists, generics over callables), then `sorted(key=...)`,
   `map`/`filter`, and maybe `Map[K, V]`, decided as one family.
5. `Ord` for records by a declared field order (for example
   `record Student(order: total desc, name)`), so `sorted` needs no function.

**Decision.** Option 1 stands for now, and the decision about 3, 4 or 5 is
**Phil's, not mine.** Request 033 does fire JC-014 trigger (a) exactly: it is
a sort by a record field, and it is the second example in a row
(`report`, then `grades`) to pay for the lack. JC-014 says that firing means
deciding function values and `Map` together. Function values are a new type
family (a `fn` type in the checker, a value representation in codegen,
generics over callables, and a decision on closures), `decisions.md` says
"General function values and lambdas wait until a concrete example needs
them", and that sentence is Phil's. Whether this example is the "concrete
example" that ends the wait is the call to make, and I won't make it
overnight. Nothing is built.

- **Meanwhile.** `examples/grades` and `examples/report` keep their
  hand-written insertion sorts. Nothing in the examples changes. No `sorted`
  of any kind is added, including the scalar one, because a scalar `sorted`
  wouldn't shorten either example (JC-014).
- **Recommendation for Phil: option 3, in two steps.**
  1. First `sorted[T: Ord](xs: list[T]) -> list[T]` (JC-014's shape,
     unchanged) when a scalar example needs it.
  2. Then, when Phil decides function values: allow a top-level `def` to be
     named as a value of type `fn(A) -> B`, no lambda syntax, no closures
     (a named function captures nothing, so there is nothing to get wrong
     at runtime). Add `sorted(xs: list[T], key: fn(T) -> K) -> list[T]`
     with `K: Ord`, ascending, stable, and make tuples of `Ord` types `Ord`
     (lexicographic). Descending is written in the key, as `-s.total`. The
     ranking becomes `sorted(students, key=rank_key)` with a 2-line
     `rank_key`. Lambdas can be added later as sugar for the same type if an
     example needs them.
  - Why 3 over 4: the examples need only a key function that has a name, and
    a named function value needs no closure rules. Why 3 over 5: a declared
    ordering on records is a second way to say the same thing and still
    leaves "sort by something else" unsolved. `Map` stays out until an
    example needs keyed lookup over data too large for a list scan.
  - Cost of 3 if Phil prefers lambdas: the `fn` type is the same, so
    nothing built under 3 is thrown away.
- **Revisit trigger.** Phil reviews this entry. Until then, a third example
  with a record sort is not new information. A sort of plain scalars with no
  record is JC-014's trigger (b), which the controller can act on without
  asking.

**Why.**

- *Phil's stated principles.* Minimal, and no feature that no example needs.
  Here two examples need it, but the smallest fix is itself a new type
  family. Choosing between C-sized options is the case "when unsure, choose
  C", and it is a language-direction call.
- *Static checking.* All of 3, 4 and 5 are checkable at compile time, but NaN
  ordering for `float` keys needs a rule (JC-014: exclude `float` from `Ord`
  until an example needs it). That is part of Phil's decision too.
- *Cost of waiting.* About 20 lines per record sort, quadratic, no new
  failure modes.

**Cost of reversing.** None. Nothing is built.

## JC-017: `.Nf` float precision in f-strings (request 034)

**Question.** `f"{average:>8.1f}"` is rejected. `examples/grades` works around
it by keeping integer totals and a hand-written `tenths` formatter (about 8
lines), which only works for non-negative values. Add precision to the format
spec subset? See
[`control/requests/034-float-format-precision.md`](../control/requests/034-float-format-precision.md).

**Options considered.**

1. Add `.Nf` for `float`, exactly Python's output.
2. Add a `round_to(x, n)` or `fixed(x, n) -> str` built-in instead.
3. Keep rejecting precision. Examples keep integer arithmetic.

**Decision.** Option 1. This is the extension JC-002 left open: its "Out of
scope" section says "when a float example needs precision, follow Python
exactly: `.Nf` rounds the exact binary value half to even". An example needs
it now, and the user-visible shape is already decided. Build it.

*Grammar.* JC-002's spec grammar becomes:

```
spec  := [align] ["0"] [width] [","] [precision]
precision := "." digit+ "f"
```

- `precision` applies to `float` only. `float` still takes no `0` and no `,`
  (unchanged from JC-002). `{x:>8.1f}`, `{x:.2f}`, `{x:8.3f}` and `{x:<9.0f}`
  are valid. A spec that is only a precision (`{x:.1f}`) is enough on its
  own.
- `N` is written as digits, `0` to `100` inclusive. `.0f` prints no decimal
  point (Python: `f"{2.5:.0f}"` is `"2"`). More than 100 is a compile error
  (`precision `.101f` is too large; the most Ouro allows is 100`). This is
  Ouro's one deviation, and it is a rejection, so the "identical to Python or
  rejected" rule holds. Leading zeros in `N` (`.01f`) are accepted as Python
  does.
- Alignment and width work as for any `float`: the formatted text is padded
  to `width`, right-aligned by default, `<` for left. Text wider than `width`
  is not truncated.

*Semantics (must equal `python3 -c 'print(f"{x:.Nf}")'` for every double).*

- Round the **exact binary value** of the double to `N` decimals, ties to
  even. Python does this and so does Rust's `format!("{:.N}", x)`. Do not
  round-trip through a shortest decimal string, and do not add 0.5. Examples:
  `0.125` with `.2f` is `0.12`; `2.5` with `.0f` is `2`; `0.1 + 0.2` with
  `.1f` is `0.3`; `2.675` with `.2f` is `2.67` (the double is below the
  tie).
- Negative values keep the sign, including when rounding gives zero:
  `-0.04` with `.1f` is `-0.0`, and `-0.0` with `.1f` is `-0.0`. These match
  Python and need a differential test.
- `nan` prints `nan` and `inf` prints `inf` (`-inf` for negative infinity),
  lowercase, with no decimal places and no sign for NaN, padded like any
  text. Rust prints `NaN` and `inf`, so the runtime must special-case NaN
  to lowercase. This matches Python's `f"{float('nan'):.1f}"` and means a
  non-finite value never traps.
- Huge values print every integer digit (`1e22` with `.1f` is
  `10000000000000000000000.0`), as Python does.
- Nothing can fail at runtime, because `N` is a literal in the spec and the
  type is checked.

*Diagnostics.* Same style as JC-002:

- `.Nf` on a non-float: ``format spec `.1f` needs a `float`, but this is
  `int` `` with `= note: convert first, as in `{float(n):.1f}``. For a `str`,
  `bool` or other type, the existing "no spec for this type" or
  "needs a `float`" error applies.
- Every other precision form (`.2` with no `f`, `.2e`, `.2g`, `.2%`, `.f`,
  `.2d`) stays "unsupported format spec", with the note changed to: `Ouro
  supports `<` or `>`, a width, `0` for zero-padding, `,` for thousands, and
  `.Nf` for floats (e.g. `{x:>8.2f}`)`. The old "precision (`.2f`) isn't
  supported yet" note is deleted. Precision above 100 gets the too-large
  error above.
- `.Nf` combined with `0` or `,` is the existing "needs an `int`" error for
  that part.

*Tooling and follow-ups.* The formatter keeps the spec text as written.
Tree-sitter's spec token must accept `.digits f`. After it lands, update
`examples/grades`: `Student` can hold the float average or compute it at
print time, `average_tenths` and `tenths` go away, and the "letter grades
from the total" comment can stay as a rounding guard (decide with the example
author).

- **Revisit trigger.** Only `.Nf` is added. `e`/`g`/`%` presentation types,
  `+` sign, `,` with floats and `0` with floats each need their own example.
  The first example that formats a thousands-grouped float (`{x:,.2f}`) fires
  the `,` extension: allow `,` before the precision with Python's output.

**Why.**

- *JC-002's own rule.* It chose a strict Python subset and named `.Nf` as the
  next step with this exact rounding, so this is the obvious extension, not a
  new idea. Because outputs are checked against `python3`, matching Python's
  half-even-on-the-binary-value rule is the only rule that keeps examples
  testable.
- *Strongly minimal.* One new spec part, used by a real example, with no new
  built-in name. Option 2 would add a name that duplicates the format
  mini-language the language already has. Option 3 leaves every
  `float` program unable to show a result, and the workaround is wrong for
  negatives.
- *Static checking.* The precision is fixed text checked against a known
  type, so there is no new runtime failure. NaN and infinity print as text
  instead of trapping.

**Cost of reversing.** Low. It is additive: everything outside the current
subset was a compile error, and nothing existing changes meaning.

## JC-018: String repetition (request 035)

**Question.** `examples/grades` draws histogram bars with a 5-line recursive
`hashes(n)`, because `"#" * n` is a type error. JC-003 rejected `str * int`
and said to revisit when repetition is needed for something a fixed-width
spec can't do, such as a count known only at runtime. Does this meet that
trigger? See
[`control/requests/035-string-repeat.md`](../control/requests/035-string-repeat.md).

**Options considered.**

1. Keep rejecting it. `hashes` stays in the example.
2. Add `str * int` and `int * str` with Python's semantics (JC-003's
   option 1).
3. Add a named function, `repeat(s, n)` (JC-003's option 2).

**Decision.** Option 2. The trigger is met on its own terms: the bar length
is a count computed at runtime from the data, and no `{x:>N}` spec can draw
it. JC-003 already settled the shape for this case, and nothing in the
request changes that reasoning. Build it.

- **Typing.** `*` also accepts `(str, int)` and `(int, str)`, and the result
  is `str`. No other mixed combinations change: `float * int`, `str * str`,
  `str * float`, `list * int` remain type errors. The existing mismatch
  message keeps its note, reworded: for `str * str` or `str * float` it says
  `= note: `*` repeats a `str` by an `int`: `"-" * 20``. The JC-003 note
  ("string repetition isn't supported") is deleted.
- **Semantics.** `s * n` is `s` repeated `n` times. `n <= 0` (including
  negative) gives `""`. An empty `s` gives `""` for every `n`. `int * str` is
  identical to `str * int`. The count is a runtime `int`, as in the example
  (`"#" * count`). `*` precedence and associativity don't change, so `"ab" * 2 + "c"` is `"ababc"`.
- **Failure.** If `len(s) * n` doesn't fit in memory (or overflows `int`),
  that is the already-accepted out-of-memory runtime failure, the same as a
  huge format width in JC-002. Check the multiplication with overflow
  detection and report it as out of memory. It must not wrap or panic with a
  Rust message. The compiler may not fold or reject large literal counts.
- **Examples.** `examples/grades` drops `hashes` and `bar` writes
  `bars = "#" * n` before the f-string, which avoids any question about
  quotes inside placeholders.
- **Revisit trigger.** `list * int`, a separate `repeat` name, or `*` on
  records that wrap a `str` each need their own example. None are added.

**Why.**

- *JC-003's trigger, as written.* It said repetition for "something a
  fixed-width spec can't do (a width computed at runtime, a rule of `-`
  characters as long as a heading)", then "add option 1 with Python's
  semantics". A histogram bar is exactly that. Reversing course now would
  mean the first example to meet the trigger doesn't count, which makes the
  trigger meaningless. Phil's "no feature that no example needs" is met: one
  example needs it, and its workaround is a recursive function that exists
  only to emulate a library call.
- *Fewer new ideas.* Python's `"#" * n` is what a Python reader writes, and
  option 3 would add a name Python doesn't have. The one cost JC-003 named,
  overloading `*` across types, is real but small: it is two typing rules,
  and mixed `int`/`float` stays an error.
- *Static checking.* No new failure mode beyond the already accepted
  out-of-memory.

**Cost of reversing.** Very low. It is additive (a checker rule and a runtime
helper), and removing it would only affect programs that use it.

## JC-019: Testing a value against a variant (request 036)

**Question.** `examples/parse` wanted `if t is Symbol("+"):` or
`t matches Symbol(text)` in its operator loop. It wrote three helpers
(`token_of`, `symbol_of`, `name_of`, about 26 lines, ~15 call sites) that turn
a token back into text to compare it. Should Ouro have an expression that
tests a value against a variant or pattern? See
[`control/requests/036-variant-test-expression.md`](../control/requests/036-variant-test-expression.md).

**Options considered.**

1. Don't build it. Tests with no binding use `==` against a constructed
   variant, and extraction keeps using `match`.
2. A non-binding test, `x is Symbol("+")` (or `x is Symbol`), that is a `bool`
   and never binds.
3. A binding test, `x matches Symbol(text)`, with Python 3.10-style or
   `let`-style scoping and narrowing.

**Decision.** Option 1. Don't build it. Nothing changes in the compiler.

- **The workaround that stands.** `enum Token implements Eq:` (`Eq` is
  opt-in, and `decisions.md` already lets an enum with `str` and `int` payloads
  derive it, as `Expr` and `Account` do). Then `next(ts) == Token.Symbol("+")`
  tests variant and payload in one expression, with no string round trip.
  That covers every `symbol_of(...) == "..."` site (about 11 of the 15).
  Extraction (`name_of` in `parse_line`, where the text is wanted, not just
  tested) stays a `match` with a `case _:` arm, which already handles
  "otherwise" without exhaustiveness fuss. So the helper set shrinks to
  `next`/`token_of` plus one extractor, and the language stays as it is.
  This is a follow-up for the `parse` example, not part of this call.
- **`is` stays narrow.** `decisions.md` uses `is` only for `x is None` and
  `x is not None`, which narrow a `T | None`. Making `is` also take a variant
  pattern would give one keyword two jobs, and `x is Symbol(...)` would have
  to decide whether it narrows to `Token` (no change) or binds. No such
  decision is made here.
- **Why not option 3.** A binding test needs a scoping rule (where does `text`
  live, and does `if t matches Symbol(text) and text == "+"` bind before the
  `and`?), a narrowing rule for `not`/`else`/early return, and an
  exhaustiveness story. That is a second pattern-matching system next to
  `match`, plus parser, formatter, tree-sitter and LSP work, for one example
  and a handful of lines.
- **Revisit trigger.** Build a test expression only if, after the `==`
  rewrite, a second example still needs an inline test of a variant whose
  payload is *not* `Eq` or must be *bound* (not just compared), at 5 or more
  sites, and `match` plus a helper is clearly worse there. If so, the first
  candidate is option 3 restricted to a single non-nested constructor pattern
  as a condition, with names bound only in the `if` body, which Phil should
  approve.

**Why.**

- *Minimal language.* "Never add a feature no example needs": the example's
  need is mostly met by existing features once `Token` derives `Eq`, which the
  request did not try.
- *No new ideas.* Option 1 uses `==`, `Eq` and `match`, all already specified.
  Options 2 and 3 add either a second meaning for `is` or a new binding form.
- *Tooling cost.* Zero here. A pattern-test expression would touch the
  checker (narrowing and scope), exhaustiveness, the formatter, tree-sitter
  and the LSP.

**Cost of reversing.** None now. A later addition is purely additive
(`is`/`matches` are not valid today), so waiting loses nothing.

## JC-020: A third catalog, and the shared-code problem (request 038)

**Question.** `examples/payroll` needed a catalog for a third contract,
`DeductionRule`, which is the trigger JC-012 named. It wrote about 25 lines of
boilerplate (`DuplicateRuleId`, the catalog record, `has_id`,
`first_duplicate_id`, `build_catalog`, `rule_ids`), a copy of
`examples/orders/pricing.ouro`. Does the trigger fire, and is the
library-defined generic `Catalog[C]` in scope tonight? See
[`control/requests/038-third-catalog-by-hand.md`](../control/requests/038-third-catalog-by-hand.md).

**Options considered.**

1. Build `Catalog[C]` now: a type parameter that ranges over contracts,
   bounded by "a contract with a required `id: str`".
2. Build only the smaller step JC-012 sketched: one shared
   `first_duplicate_id` (and `has_id`) that every catalog imports.
3. Build nothing; the copies stand; record that the trigger fired and leave
   the direction to Phil.

**Decision.** Option 3. It is Phil's call; nothing is built tonight.

- **Does the trigger fire?** Yes, by its first clause ("a third contract
  needs a catalog"). But JC-012 also said what firing leads to: a *library-
  defined declaration* (a v1 "later candidate"), "with no compiler special
  case". That is not something to build unattended.
- **What `Catalog[C]` needs, precisely.** Two new pieces of language
  machinery, neither of which exists. (a) A type parameter that stands for a
  *contract* (today a contract is not a type, so `Catalog[DeductionRule]`
  cannot name one, and `rules: list[C]` has no meaning). (b) A bound on that
  parameter, "`C` is a contract that declares `id: str`", which is a
  structural bound on contract fields. Today's bounds only name capabilities
  (`Eq`, `Ord`). Both are checker, formatter, tree-sitter and LSP work, and
  (b) in particular drifts into the library-defined-forms design that
  `v1.md` places after v1. JC-012 rejected both for that reason, and one
  more copy does not change the reasoning: the cost is lines, not
  correctness (the request says nothing went wrong).
- **The smaller step (option 2) is not buildable as a sharing mechanism
  today.** Each example is a separate program; its modules import only from
  its own directory (`from cents import ...`). There is no standard-library
  module or search path that two examples could both import, so "a shared
  `first_duplicate_id`" would still be one copy per example. A library of
  Ouro-written stdlib modules is its own direction-changing feature (module
  search path, versioning, what ships with the compiler) and is not added
  just for a 9-line function.
- **What the examples do meanwhile.** Keep the per-example copies. Within one
  program, the helper is already shared across contracts (an app with two
  catalogs imports one `first_duplicate_id`), which is where JC-012's saving
  of 40 to about 10 lines holds. `examples/payroll` stays as written.
- **Phil's decision, with a recommendation.** (A) Keep copies until M6 (typed
  actions) gives a real second consumer of the same catalog path; at that
  point the duplication has a cost beyond lines, and the library-declaration
  design has a concrete use. (B) Add an Ouro-written standard library
  (`std.catalog` with `first_duplicate_id` only) as the smallest sharing
  mechanism. (C) Build contract-typed generics. Recommendation: A. If Phil
  wants something now, B before C, because B is additive and removes the
  copied logic without new type-system ideas, although it still leaves the
  record and `build_catalog` per contract.
- **Revisit trigger.** The next of: a fourth catalog; a catalog behavior that
  must be the same in every copy and has diverged (dispatch, async, actions);
  or Phil starting the library-defined declarations work. Any of these
  reopens A/B/C.

**Why.**

- *Minimalism.* Phil's rule is to leave direction-changing questions for him.
  A contract-typed, field-bounded parameter is exactly that, and JC-012
  already recorded it as such.
- *Static checking.* No loss. `build_catalog` stays the only constructor of
  each catalog (`private` field), so the duplicate-id check cannot be skipped
  in any copy.
- *Consistency.* JC-012's trigger is honored by recording that it fired and
  by saying what it now needs, not by quietly widening the language.

**Cost of reversing.** None. Nothing changes. Any later `Catalog[C]` or
shared module is additive, and each copy migrates by deleting its local
functions.

## JC-021: `Date` weekday (request 039)

**Question.** Pro-rating by working days needs the day of the week.
`examples/payroll` wrote a 9-line days-since-1970 civil-calendar algorithm
(`weekday`) on raw ints, checked against Python's `datetime`. Should `Date`
gain a weekday, and in what spelling? See
[`control/requests/039-date-weekday.md`](../control/requests/039-date-weekday.md).

**Options considered.**

1. Don't build it. The hand-written algorithm stays.
2. `Date.weekday`, a property like `.year`, numbered as in Python
   (Monday = 0 to Sunday = 6).
3. As 2, but ISO numbering (Monday = 1 to Sunday = 7).
4. As 2, plus days-in-month and `Date + days`.

**Decision.** Option 2 (weekday only). Build it.

- **Spelling.** `d.weekday`, an `int`-valued property of `Date`, spelled
  exactly like `.year`, `.month` and `.day` (today `Date` has only those
  three fields and the static `Date.of`; it has no methods, and a method
  would need new machinery that a property avoids). It is not a call:
  `d.weekday()` is the existing "not callable" error on an `int`. Add this
  note to that error when the callee is a `Date` field access:
  ``= note: `weekday` is a field, like `year`: write `d.weekday` ``. (Do this
  only if the error site can see it cheaply; if not, skip it.)
- **Numbering.** Monday = 0, Tuesday = 1, ..., Sunday = 6, the same as
  Python's `date.weekday()`, so the request's wanted `.weekday() < 5` becomes
  `d.weekday < 5` for "Monday to Friday". ISO (1 to 7) is rejected: the
  Python reader's habit is the 0-based one, and `Date` has no `isoweekday`
  to disambiguate. The number is documented in the field's error note and
  README, not a new enum, because no example matches on days by name.
- **Semantics.** Total: every `Date` has a weekday, so there is no failure
  path and the type is `int`, not optional. The calendar is the proleptic
  Gregorian one that `Date.of` already validates against. Compute from days
  since a known weekday with a floored (Euclidean) remainder so dates before
  1970 are right. Reference points for tests: `2026-03-01` is `6` (Sunday),
  `2026-03-02` is `0`, `1970-01-01` is `3` (Thursday), `2000-02-29` is `1`.
- **Error wording.** The `Date` field error becomes ``a `Date` has `.year`,
  `.month`, `.day` and `.weekday` ``.
- **Not built: days in a month and `Date` plus days.** The payroll `Period`
  carries `days: int` by hand, which is one field, not an algorithm, and the
  request calls these "also missing" rather than blocking. Revisit when an
  example computes a period end or a due date from a `Date`.
- **Payroll follow-up (not part of this call).** `is_workday` builds a `Date`
  from the period's year and month, and `Date.of` returns `Date | None`, so
  the follow-up `match`es on it (`None` is "not a workday"). The 9-line
  `weekday` function goes away; the optional stays visible, which is the
  honest result.
- **Revisit trigger.** `Date` days-in-month or addition: the first example
  that has to do date arithmetic beyond "what weekday is this".

**Why.**

- *Minimal language.* One field, no new syntax and no new kinds of members.
  It rides on the existing `DatePart` access path (`.year`, `.month`,
  `.day`).
- *Static checking.* The request's algorithm is the kind of code that is
  easy to get wrong (month rotation, era arithmetic); moving it into the
  compiler removes that risk and adds no runtime failure.
- *Consistency.* Same shape as the other `Date` fields, Python's numbering.

**Cost of reversing.** Low. It is additive; removing the field affects only
programs that use it.

## JC-022: Two-argument `min` and `max` (request 040)

**Question.** `min` and `max` take one list and return `T | None`.
`examples/payroll` caps and floors values constantly (`raw` at 7500, `hours`
at 40) and wrote `a if a < b else b` three times, since `min([a, b])` is
`int | None`. Should `min(a, b)` and `max(a, b)` exist beside the list form?
See
[`control/requests/040-two-argument-min-max.md`](../control/requests/040-two-argument-min-max.md).

**Options considered.**

1. Don't build it; keep the conditional expressions.
2. Overload by arity: `min(a, b)` returns `T`, `min(xs)` still returns
   `T | None`.
3. Distinct names (`min2`, `clamp`).

**Decision.** Option 2. Build it.

- **Precedent.** Overloading by arity already exists: `range(stop)` and
  `range(start, stop)` are the same builtin with 1 or 2 arguments, and
  Python's `min` is spelled both ways. Nothing else in Ouro is overloaded by
  type or by user definition, and this does not change that.
- **Signatures.** `min(a: T, b: T) -> T` and `max(a: T, b: T) -> T`, with
  `T` one of `int`, `float`, `str`, the same element types the list form
  accepts. `Date` is not added: no example needs it, and the list form does
  not take it either. Both arguments must have the same type, as for any
  comparison: `min(x, 0)` with `x: float` is the usual int/float mismatch
  error (no implicit mixing); `min(1, 2.0)` likewise. Positional only, no
  keyword arguments (as for the list form and `len`).
- **Result is not optional.** Two present values always have a smaller one,
  so the return type is `T`. This is the whole point; the `T | None` rule in
  `decisions.md` covers *data-dependent* lookups, and two arguments are not
  data-dependent.
- **Semantics.** `min(a, b)` is `b if b < a else a`; `max(a, b)` is
  `b if b > a else a`. Ties return `a` (they are equal, so only observable
  for floats `0.0` / `-0.0`). Float NaN: every comparison with NaN is false,
  so a NaN in either position leaves `a`: `min(nan, 1.0)` is `nan` and
  `min(1.0, nan)` is `1.0`, the same as Python. No trap, no new failure mode;
  `float` is not `Eq` already because of NaN, and this follows the existing
  IEEE rules. Evaluation order is `a` then `b`, each once.
- **Diagnostics.** The current "takes exactly one argument" error (with the
  `min([a, b])` note for two or more) is replaced for these two names. With
  3 or more arguments: ``` `min(...)` takes one list or two values ``` with
  note ``` for more than two, write a list: `min([a, b, c])` ``` (and
  mention it returns `int | None`). With 0 arguments, the same first line. A
  single argument that is not a list keeps the existing ``` `min` works on
  `list[int]`, ... ``` error. Two arguments of the wrong type use the usual
  argument-mismatch wording: ``` `min` works on `int`, `float` and `str` ```.
- **Tooling.** No grammar change (it is an ordinary call). Update the
  checker, the interpreter and codegen (use `Ord` comparison with
  `PartialOrd` for floats so NaN follows the rule above), and the LSP
  signature/hover text if it lists builtins.
- **Examples.** `examples/payroll` replaces its three conditional
  expressions with `min(raw, 7500)` and `min(hours, 40)`.
- **Revisit trigger.** `Date` or three-argument forms each need an example.
  Do not add `clamp`; `max(lo, min(x, hi))` is enough.

**Why.**

- *Minimal language.* One accepted shape on two existing names; Python
  readers expect it, and `range` already sets the arity precedent.
- *Static checking.* Removes a place where a `T | None` would have to be
  unwrapped or an unsafe default invented, and adds no runtime failure.
- *Consistency.* Same element types as the list form; same no-mixing rule as
  `<`.

**Cost of reversing.** Very low. Additive: a program using it would go back
to a conditional expression.

## JC-023: Library modules are test-only for now (OURO-14)

**Question.** Library modules need a real module to ship. Which one?

**Decision.** None yet. The loader is built and tested with `ouro_testlib`,
which exists only under `cfg!(test)` or when `OURO_TEST_LIBRARY` is set, so
users never see it. The planned modules, `checks` and `json`, belong to
OURO-16 and OURO-19; the first of them replaces the test module.

**Cost of reversing.** Very low. Adding a real module is one table entry.

## JC-024: Library files are extracted to a temp dir (OURO-14)

**Question.** How does go-to-definition open a library module that is not on
disk? Options: a virtual URI scheme, or a real file.

**Decision.** Extract the file to a temp dir and return its `file://` URI.
Every editor opens it with no client support, while a virtual scheme needs
one per editor. Cost: a stray temp file, and edits to it are lost.

**Cost of reversing.** Low. Only the URI mapping in `lsp/project.rs` changes.

## JC-025: `T: Ord` bound, `Invalid` record, internal regex module (OURO-16, owner's call)

**Question.** How do generic rules like `between` compare values, what is
`Invalid`, and how does `matches` reach a regex engine?

**Decision.** Owner's calls, from the ticket.

- Q1: generic functions get a `T: Ord` bound (int, float, str, Date, DateTime;
  `< <= > >=`, f-strings, `str()`; not `==`).
- Q2: `record Invalid:` with `message: str`, not `record Invalid(str)`.
- Q3: `matches` calls an internal `ouro_regex` module that only shipped library
  files can import.
- Regex scope: literals, `.`, classes, `\d \w \s`, escaped punctuation, `* + ?`,
  groups and `|`. No `{m,n}`, lazy quantifiers or backreferences. Always
  whole-string, with `^` and `$` invalid. An invalid pattern stops the program
  at runtime.

**Cost of reversing.** Medium for the `Ord` bound and `Invalid`, since the
checks library and fixtures use them. Low for the regex scope.

## JC-026: Details chosen while building `checks` (OURO-16)

**Question.** The ticket left these small points open.

**Decision.** Made in the run, each cheap to change.

- Parameters are `min_len`, `max_len`, `low` and `high`, because `min` and `max`
  are built-ins and can't be rebound. The messages are the ones in
  `checks.ouro`.
- `\d \w \s` are ASCII-only.
- Inside a class, `{ } .` are literal. A `^` that is not first, and any `$`, are
  invalid. A stray `]` outside a class is literal.
- The engine simulates all paths (no backtracking) and recompiles the pattern
  on every call.
- A bad-pattern trap is reported at the line in `<ouro>/checks.ouro`, not at the
  user's call.
- A type parameter has one bound, so `==` on a `T: Ord` is always rejected.
- The `Ord` call-site notes are "pass `.value`" for a wrapped record and "only
  int, float, str, Date and DateTime are `Ord`" for other types.
- The descriptions in `checks.ouro` are `#` comments, because docstrings only go
  on records and fields.
- `Date.of` returns `Date | None`, so a caller must narrow before `between`.

**Cost of reversing.** Low. Each is a small change in the engine or the module.

## JC-027: The Checked contract (OURO-17)

**Question.** How does the built-in `Checked` contract work at runtime?

**Decision.** Made in the run, each cheap to change.

- `Checked` is imported with `from checks import Checked`, as `json.md` shows.
  It isn't in the prelude, because the prelude stays empty.
- The resolver intercepts that import, as it does for `from ledger import
  posting`. A contract hook can't take an untyped `self` yet, so `Checked`
  can't be an Ouro `contract` in `checks.ouro`. That file has a `#` comment
  describing it.
- Only the shipped `checks` counts. A project's own `checks.ouro` still wins,
  and then `implements Checked` reports "isn't available".
- A record has one contract: `implements Checked` or `implements Eq`, not both.
  A record wrapping a value already gets `Eq` from its base.
- `check` is a `def` (not a property) with only `self`, returns `None` and
  raises exactly `Invalid`. Anything else is reported at `check`. A missing
  `check` is reported at `implements Checked`. This keeps the hook one shape.
- An enum can't implement `Checked`. A generic record already can't have
  methods.
- Constructor, wrap and `replace` calls go through the existing `call_raises`,
  so unhandled ones are errors. A top-level `Handle("phil")` is an error until
  OURO-18 checks constants.
- `check` can't build its own type, directly with `Handle(...)` or with
  `replace`. It would run itself forever. Other methods may build the type.
- A checked build is `{ let t = <build>; <check>(t.clone()).map(move |_| t) }`
  through `Gen::failing`. Fields filled from defaults are checked too.
- Hover on `Checked` says it is a contract, names its hook and what runs it. It
  leaves out decoding until decoding exists (OURO-8).
- No change to the formatter or tree-sitter, since `implements <type>` already
  parses.

**Cost of reversing.** Low for the messages and hover. Medium for moving
`Checked` into `checks.ouro`, which needs `self` hooks in contracts.

## JC-028: Compile-time checks on constants (OURO-18)

**Question.** How does a checked record built from constants get its `check` run while compiling?

**Decision.** Made in the run, each cheap to change.

- **How the check runs:** the compiler generates a probe program and runs it, rather than using an interpreter, which would duplicate codegen semantics (show, f-strings, overflow, regex). The same generated code decides, so it can't disagree with runtime. Cargo builds it in `<build_dir>-probe`.
- **What counts as constant:** a constructor or wrap where every explicit argument is a literal, `None` or a negated number. Field defaults are always constant. `replace` and nested constructor arguments stay at runtime.
- **A constant build doesn't raise:** `h = Handle("phil")` works at top level and in `main`. A `try` around only constant builds gets the existing "nothing in this `try` can raise" error.
- **The error:** at the call, "`Handle("Phil!")` fails its check: <message>", with a note that `check` ran while compiling, and a note per default used ("`high` uses its default `10`").
- **A trap or a run over 10 s:** a compile error at the first site that didn't report.
- **A probe build failure** is an error diagnostic (exit 1), not the internal-compiler-error exit code 3, because `check_project` returns diagnostics only.
- **Sites unreachable in codegen** are ignored when the probe exits 0.
- **Where it runs:** `check_project` and `compile_project` (`ouro check`, `build`, `run`). The language server doesn't run probes, because that would call cargo on every edit. It still treats constant builds as not raising.

**Cost of reversing.** Medium. Dropping the probe for an interpreter means reimplementing codegen semantics. The messages and the constant rule are cheap to change.

## JC-029: The Json contract (OURO-19)

**Question.** How do `implements Json`, `encode` and strict `decode` work?

**Decision.** Made in the run, each cheap to change. Plan: `docs/plans/json.md`.

- New construct folder `constructs/json/`, fixtures in `tests/fixtures/json/`.
- A record still has one contract (`decisions.md`), so `Json` can't combine with `Checked` or `Eq`. Field checks still run through `Checked` wraps. A record's own check on decode needs several contracts per record: a later language change.
- A single-value record (`record X(base)`) is `Json` when its base is, without declaring it. It goes on the wire as its base value, and decoding runs its `check`, where an `Invalid` becomes a problem at that path.
- Enums opt in: plain (case name) and payload (`{"type": ...}`). Enums with values don't exist yet.
- Generic records are encoded per concrete type. `record Page[T] implements Json` accepts fields of type `T`, and `encode`/`decode` on `Page[User]` where `User` isn't `Json` is an error at the call.
- `Json` is in scope inside the shipped `json.ouro`. Elsewhere it needs `from json import Json`, like `Checked`.
- A `Json` type can't declare its own `encode` or `decode` method. Calling `encode` on a non-`Json` type says "`X` isn't `Json`".
- Encode output looks like Python's `json.dumps`: fields in declaration order, `None` as `null`, non-ASCII as is, RFC 8259 escapes. A NaN or infinite float traps ("can't encode nan as JSON").
- Problem messages: `missing`, `unknown field`, `expected a string, got a number`, `expected an integer, got a fraction`, `out of range for int`, `unknown case "X"`, `expected a date like "2026-02-14"`. Text that isn't JSON is one problem at path `""`, `isn't JSON: <what> at line L, column C`. A non-object top level says `expected an object, got an array`.
- **Generic `decode` takes its type from the expected type:** an annotation, including `x: Page[User] = Page.decode(t) except ...`, because there is no `Page[User].decode` syntax.
- **No type parameters at a call:** `encode`/`decode` on a type that still contains a type parameter is an error at the call, since there are no `T: Json` bounds yet.
- **Nested optionals aren't flattened:** a `Page[int | None]` field of type `T | None` can't tell a nested `None` from an absent one on the wire.
- **Exponent numbers aren't ints:** `1e2` is not an `int`, consistent with `1.0`.
- **Datetimes on the wire** need `Z` or `±hh:mm` and no fractional seconds.
- **`out of range for float`** is a new message, for numbers too large for a float.
- **`implements Json, Checked`** is a parse error today (one contract per record). There is no Json-specific message.

**Cost of reversing.** Low for the messages and wire formats. Medium for allowing several contracts per record, which touches the parser and every contract check.

## JC-030: Wire names for Json (OURO-20)

**Question.** How does a `Json` type put its fields on the wire in camelCase?

**Decision.** Made in the run, each cheap to change. Plan: `docs/plans/json-wire-names.md`.

- `Names` is a plain enum in the shipped `json.ouro`, `enum Names: AsWritten, Camel`, imported with `from json import Names`. Leaving `names=` out means `Names.AsWritten`.
- `names=` takes any `Names` value at runtime, not only a constant, so a later `Router(names=...)` can store it and pass it on.
- A wire-name clash is checked at the declaration of every type that implements `Json`, for every naming option. `user_id` and `userId` in one record is an error even if nothing encodes it with `Names.Camel`. Message: "fields `user_id` and `userId` both go on the wire as `userId` with `Names.Camel`". It points at the second field, with a label on the first.
- Camel rule: drop each `_` that comes after a letter or digit and is followed by one, and uppercase the next character (`like_count` becomes `likeCount`, `line_2` becomes `line2`). Leading and trailing underscores stay. Nothing else changes case.
- `Names` renames only record and payload-variant field names. Plain enum case names and the `"type"` key stay as written.
- `names` is keyword-only. Passing it by position is the usual "takes N arguments" error.
- Both wire names are worked out at compile time. Generated functions take a `__camel: bool` and pick between two string literals, so the runtime does no renaming.

**Cost of reversing.** Low for the camel rule and messages. Medium for the clash check at declaration, which would need to move to the call if it proves too strict.

## JC-031: Web forms (OURO-9)

**Question.** How much of docs/web-forms.md is built now, and how do library-defined forms work before Ouro has macros?

**Decision.** Made in the run, unreviewed. Plan: `docs/plans/web-forms.md`.

**Superseded (2026-12-06).** Phil rejected compiler-known forms: they become library macros. See "A small compiler; the rest is Ouro" in decisions.md.

- Forms (`group`, `detail`, `listing`, `action`) are compiler-known and gated on an import from the shipped `web` module, like `posting` and `Json`. Libraries can't define new forms in Ouro yet; the parser shape is generic so `model` and `dependency` can reuse it.
- No HTTP server. Endpoints are reached through `handle(Router, Request) -> Response`. `serve()`, guards and the test client come with OURO-11.
- A typed parameter that isn't `Json` (a dependency) is a compile error saying dependencies come with serve.md.
- `load` takes one id parameter: `int`, `str`, or a record wrapping one of them. A path segment that doesn't decode gives a 422 `ValidationError` with path `id`.
- A listing body returns an in-memory `list[T]` and the form pages it (`limit` 1–200, default 25; `offset` ≥ 0). `filters`, `sort` and `search` wait for OURO-10, because they name model columns.
- Members must be declared in their group's module. An unmatched route is a 404 with an empty body.
- Returned and raised errors differ only in which list declares them. Rollback waits for the ORM and serve tickets.
- Wire names come from `Router.names` and apply to every decode and encode in `handle`.
- Routes follow web-forms.md: `GET <path>/<id>`, `POST <path>/<id>/actions/<name>`, `POST <path>/actions/<name>`. A wrong method on a known path is a 404, not a 405.
- One input parameter decodes from the whole request body. With two or more, the body is an object keyed by parameter name, under the router's names.
- A group is a `Group` value holding its path and a route number. `handle` dispatches on that number, because an Ouro record can't hold a function.
- `Router.names` is `Names | None`, with `None` meaning as written, because a field default can't be an enum case yet.

**Cost of reversing.** Low for the status codes and paging limits. Medium for the compiler-known forms, which a later macro system would replace.

## JC-032: str methods and now() (OURO-21)

**Question.** How do the first methods on `str` and the `now()` built-in behave? Plan: `docs/plans/str-methods-now.md`.

**Decision.** Made in the run, unreviewed.

- Built-in types now get methods, starting with these four on `str`.
- The names follow Python (`startswith`, `endswith`, `lower`), and `contains` is a method. `in` stays list-only.
- `"a" in s` stays an error, but its note now points to `s.contains(x)`.
- Each method takes exactly one positional `str` argument (`lower` takes none). There are no keywords, no tuple of prefixes and no start/end.
- `lower` uses full Unicode lowercasing.
- An empty argument gives `True`, as in Python.
- `split`, `strip`, `join` and `chars` stay free functions. The "no method" note lists the four `str` methods.
- `now()` returns UTC only and takes no arguments.

**Cost of reversing.** Low. Adding methods later is additive. Changing `lower` or the empty-argument rule would change program output.

## JC-033: Method chains across lines (OURO-22)

**Question.** How does the formatter break a long `.method(...)` chain? Plan: `docs/plans/chains.md`.

**Decision.** Made in the run, unreviewed.

- Only chains of two or more method calls break this way. A single long method call keeps breaking its arguments.
- It applies only inside brackets. The formatter never adds parentheses, so a long chain at depth 0 keeps today's argument breaking.
- The head (everything before the first method call, such as `self.items` or `f(x)`) stays on the first line. Each `.name(args)` goes on its own line at the same indent as the head, like broken binary operators. Field accesses and `[i]` after a call stay on that call's line.
- The chain is one group: if it breaks, every link breaks. Each argument list still fits or breaks on its own.

**Cost of reversing.** Low. Only formatter output changes.

## JC-034: Lending functions and `with` (OURO-23)

**Question.** Which details does the built lending design leave open? Plan: `docs/plans/lends.md`.

**Decision.** Made in the run, unreviewed.

- `Outcome` is `enum Outcome: Ok / Failed` in `sema/prelude.ouro`. A user's own `Outcome` hides it.
- `yield` is only a statement: `yield e`, `name = yield e` or `_ = yield e`.
- `yield` may be at the top of the body or in `if`/`elif`/`else` and `match` arms, not in `try`, `except` or `with`.
- Only top-level `def`s and `fn(...) -> T lends` types can lend. Methods, hooks, properties, `main`, forms and generic `def`s can't.
- `return g(...)` counts as that path's yield. It is allowed only before the yield, and `g` must lend exactly `T`. Any other `return` is an error.
- The `with` callee must be a call to a lending top-level `def` or a lending `fn` local or parameter. `as name` is required, `as _` is allowed, and the name stays inside the block.
- A lending function always lowers to `Result<(), __Raised>`, even without `raises`, and is never a tail-call loop.
- An error that reaches the function's edge after the yield is reported as "cleanup can't raise".

**Cost of reversing.** Medium. Loosening the placement rules is additive. Changing the lowering or the `Outcome` shape touches every stage.

## JC-035: ORM models, sessions and writes (OURO-24)

**Question.** Which details does the built ORM design leave open for models, sessions and writes? Plan: `docs/plans/orm-models.md`. Design: `docs/orm.md`.

**Decision.** Made in the run, unreviewed.

- `model` reuses the form declaration; the parser reads its body as record fields. The only setting is `table="..."`, required and a string literal. `model` resolves only when imported from the shipped `orm` library.
- A model is a nominal, immutable record. `id: UserId` also declares `UserId` as `record UserId(int)` in the model's module, importable from other modules.
- `orm.ouro` holds `record Database` and `record Session` (each one `handle: int`), stub functions with compiler-written bodies (`connect`, `begin`, `commit`, `rollback`, `create_tables`), and `transaction` written in Ouro as a lending function.
- The runtime keeps a thread-local registry of `rusqlite` connections by handle. `rusqlite` (`bundled`) is behind the runtime cargo feature `orm`; the generated manifest turns it on only when the program imports `orm`.
- `connect(path: str) -> Database`. `":memory:"` works. `PRAGMA foreign_keys = ON` is always set.
- `create_tables(db)` runs `CREATE TABLE IF NOT EXISTS` for every model in the program, in declaration order. There is no CLI dev command.
- Columns: `id INTEGER PRIMARY KEY` (no AUTOINCREMENT, so a freed id can be handed out again). `DateTime` and `Date` are ISO text, `bool` is 0/1, enums are stored by variant name (payload-free enums only). Any other field type is a compile error at the field.
- A relationship `author: User` becomes the record field `author_id: UserId`; `User | None` becomes `UserId | None` (a nullable foreign key). Reading `post.author` is an error: "`author` is not loaded; relationships are loaded by queries".
- Model compile errors: no `id`; `id` with a default; id type name already taken; two models sharing an id type; duplicate table name; a field clashing with a derived `<rel>_id`; an unknown setting; constructing a model directly (`User(...)`). A model doesn't implement `Json`, and nothing checks it: using one as Json is not diagnosed specially.
- `session.add(Model, ...)` errors: missing required field, `id=`, unknown field, wrong type, `author=` (hint: set it by id, `author_id=`). `session.update(row, ...)` has the same rules except the required check, plus an error when no fields are given. `session.delete(row)` returns `None`.
- Runtime failures trap with a message: SQLite errors (constraint, foreign key, unopenable file), `update` or `delete` on a missing row, and a nested `transaction` on the same `Database`.
- Defaults are evaluated in Ouro at `add` time, so `now()` is read once per insert. Insert is `INSERT ... RETURNING *`.
- Changed in step 6: a model field default may be any expression typed against the field (`now()`, `Role.Guest`), not only a constant.

**Cost of reversing.** Medium. Renaming `<rel>_id` fields or the column mapping changes the checker, codegen and stored data. The error rules and trap behavior are additive or local. Moving `rusqlite` out of the feature flag touches the manifest generation only.

## JC-036: ORM queries (OURO-25)

**Question.** Which details does the built ORM query design leave open? Plan: `docs/plans/orm-queries.md`. Design: `docs/orm.md`.

**Decision.** Made in the run, unreviewed.

- Placeholders are plain `?` in order of appearance; a reused value is sent twice.
- `col == v` with `v` optional becomes `IS ?`, and `!=` becomes `IS NOT ?`. String `+` becomes `||`.
- `.contains(s)` is `instr(x, ?) > 0`; `.startswith` and `.endswith` use `substr` and `length` (true for an empty `s`); `.lower()` is `lower(x)`; `len(x)` is `length(x)`. All are case-sensitive, as in Ouro.
- `x in []` is `0` and `not in []` is `1`. `x in list` is `IN (?, ?, ...)`, built at runtime.
- A condition may name only the query's own model or columns reached from it through relationships. Other models are an error, and so is a subquery that refers to the outer query.
- Each relationship path adds one join, alias `<table>_<field>` per hop (`posts_author`). An optional relationship gives a `LEFT JOIN`. A path used several times is joined once. Multi-hop paths are allowed.
- `order_by` arguments are column expressions, optionally ending in `.desc`. A later `order_by` replaces the earlier one. There is no `.asc`.
- `limit` and `offset` take any `int` expression, sent as a placeholder. A negative value traps with a message.
- `select` takes exactly one column expression and returns `Query[ColType]`. After `select` only `all`, `first`, `count`, `exists` and use inside `in` are allowed; anything else says "call `.select` last".
- `first` adds `LIMIT 1` after any offset. `count` is `SELECT COUNT(*) FROM (...)`, so it respects limit and offset. `exists` is `SELECT EXISTS(...)`.
- Query-level `update` and `delete` run as one statement `... WHERE id IN (SELECT <t>.id FROM ... joins/where/order/limit)`. `update` needs at least one field; values may use the model's own columns (`Post.like_count + 1`); it rejects `id`, unknown fields and relationship names. Both return `int`.
- A column used outside a query method is an error ("`Post.text` is a column; columns can only be used inside query methods"). A call with no SQL form is "can't run `f(...)` in the database". `/`, `%` and other methods have no SQL form either.
- `.desc` is typed as a hidden `Desc[T]` record from `orm.ouro`, and is only valid in `order_by`.
- A column reached through an optional relationship has an optional type.
- Comparing an optional column with a plain value uses `IS` / `IS NOT`, so NULL counts as not equal, as in Ouro.
- `update` values may not use columns reached through relationships (compile error).
- `first()` on a `select` of an optional column returns `None` both for no row and for a NULL value.
- An offset without a limit renders `LIMIT -1 OFFSET ?`.
- The language server has no completion, so there is no query-method completion. Hover and go-to-definition cover queries.

**Cost of reversing.** Medium. The SQL mapping is in `constructs/orm/sql.rs` and `query_codegen.rs`, so most single rules are local changes plus fixture updates. Changing the join alias scheme or the `IN (SELECT ...)` form for update and delete changes the runtime too.

## JC-037: ORM relationship loading (OURO-26)

**Question.** Which details does the built relationship loading leave open? Plan: `docs/plans/orm-loading.md`. Design: `docs/orm.md`.

**Decision.** Made in the run, unreviewed.

- `.load(path, ...)` takes one or more paths, and every step must be a relationship. A plain column is an error ("`Post.text` is a column; `.load` takes relationships"). Loads reuse the join aliases and LEFT JOIN rule of OURO-25, so a load and a `where` on one path share a join.
- `.load` is a building method and goes before `select` ("`load` can't follow `select`"). `count`, `exists`, `update` and `delete` keep the joins but don't read the loaded columns.
- Values from record fields, dicts and globals count as having nothing loaded, and the error says where the value came from. There are no runtime traps; a slot read that isn't loaded is unreachable and panics with "not loaded".
- Mixing a parameter-derived value with anything else at a merge gives "nothing loaded".
- `session.add` and `session.update` return rows with nothing loaded. This differs from `docs/orm.md`, which says `update` keeps the loads.
- If a call needs both `post.author` and `post.author.team`, only the first missing step is reported.
- A function value that is only stored or passed on (not called here) is checked inside the callee under the runtime rule (it reads every relationship its parameter type can reach; a path stops before it revisits a model).
- Equality and printing ignore loaded slots.
- The analysis follows bindings, `if`/`match`/`try` merges, list literals and `+`, comprehensions, indexing, list methods with lambdas, optional narrowing, function calls and returns (to a fixed point, across modules, including functions passed by name to `map`/`filter`) and reading a loaded relationship. Ouro has no loop statements or `append`, so there is nothing to follow there.
- The language server gives hover and go-to-definition on `.load`, load-path steps and `post.author`. There is no completion.
- The web-forms group `load=` is not built.

**Cost of reversing.** Medium. The rules are in `constructs/orm/loads.rs`, `load_state.rs` and `loads_summary.rs`. Making `update` keep loads, or following loads through record fields, changes the analysis and the row decoders.

## JC-038: Sessions in web forms (OURO-28)

**Question.** Which details does the built session support in web forms leave open? Plan: `docs/plans/web-sessions.md`. Design: `docs/web-forms.md`, `docs/orm.md`.

**Decision.** Made in the run, unreviewed.

- `web.ouro` imports `from orm import Database, Session`, and `Router` gets `database: Database | None = None`. Every web program links SQLite; simpler than gating the import.
- Sessions are matched by type: a form parameter typed `orm.Session` is the request's session. Built in, not the `orm.session` dependency from `serve.md`, which stays with OURO-11.
- A form takes at most one `Session` parameter, in any position after the object. A second one is an error. Listings may take one too.
- A transaction starts only for an endpoint that uses a session: a `Session` parameter, or a group whose `load` takes one.
- The transaction starts before decoding. A 422 rolls back an empty transaction.
- Commit when the status is below 400. Roll back on every 4xx and 5xx.
- Runtime traps: endpoint uses a session but `Router.database` is `None`; database already has an open session (existing `begin` trap); COMMIT fails.
- `load=` takes `(id)` or `(Session, id)`, session first. Any other two-parameter shape is an error.
- In a not-loaded error for a form, the primary span is the read inside the detail or action; a label on `load=` says "these `Post` rows come from `dao.get_post`"; the help points at the query in that function. The label names the callee as written (`get_post`, or `dao.get_post` if imported that way).
- A `load=` that isn't a named function gets the walker's existing state for a call through a function value.
- Deviation from the plan: the session note in hover appears on the form member hover, because parameter names aren't hover targets.

**Cost of reversing.** Medium. Codegen wraps each session handler in a closure with `request_begin` and `request_end`; the checker rules are in `constructs/web/forms.rs`, the load analysis in `loads.rs` and `loads_summary.rs`. Moving to the `orm.session` dependency means replacing the by-type match.

**Superseded.** By JC-042 to JC-056 (OURO-32): the Session-by-type rule and the one-`Session` limit, "commit below 400" (now `Outcome`: raised rolls back, a returned error commits), `Router.database`, and `load=(session, id)` (now dependency parameters, then the id).

## JC-039: Listings over a query (OURO-29)

**Question.** Which details does a listing over an ORM query leave open? Plan: `docs/plans/listing-query.md`. Design: `docs/web-forms.md`, `docs/orm.md`.

**Decision.** Made in the run, unreviewed.

- `q.map(f)` (a lambda or named function, `fn(T) -> U`, no `raises`) returns a hidden `orm.MappedQuery[T, U]` with no methods. The listing needs `T` to check `sort=` and to decode rows.
- A listing's `return` accepts `list[I]`, `Query[I]` or `MappedQuery[M, I]` against `-> list[I]`. Mixing list and query returns, or two models, is an error.
- A query listing needs a model row type. A query after `select` is an error.
- An unmapped `Query[M]` listing can't be written yet, because a model can't implement `Json`. In practice the body returns `q.map(f)`.
- `sort=` is a list literal of columns of `M` (own or through relationships, which add joins), each optionally `.desc`. A relationship field is not a column, and a column listed twice is an error. Every storable scalar column is orderable.
- `sort=` on a listing that returns a plain list is an error.
- Order: the request's `sorts`, the declared `sort=`, the query's own `order_by`, then `M.id`. No dedupe.
- Listing terms use `ASC/DESC NULLS LAST`. Plain `.order_by` is unchanged.
- The listing's limit and offset replace the query's. `total` is `COUNT(*)` with no order, limit or offset.
- Request `sorts` is `[{"column", "direction"?}]`. Direction is `"asc"` (default) or `"desc"`. The column must be in `sort=`. Names follow `Router.names` per path segment (`author.handle`). Problems go into the 422, which lists the allowed columns.
- A `sorts` key on a plain-list listing stays an unknown-field 422.
- Internal: the runtime has `orm::Mapped<T, F: ?Sized>{query, f}` with manual Clone, PartialEq, Debug and Show, and `types.rs` maps `MappedQuery` to it. `Typed` gains `listing_sources` and `listing_sorts`. The parser, formatter and tree-sitter grammar need no change: `sort=` is already a keyword setting and `.map` an ordinary method call.

**Cost of reversing.** Medium. The checks are in `constructs/web/listing.rs`, the lowering in `listing_codegen.rs`, and the runtime in `runtime/src/orm_query.rs` and `web.rs`. Making `MappedQuery` public or allowing an unmapped `Query[M]` return touches the return rules in `listing.rs` and the type mapping.

## JC-040: Listing search= (OURO-30)

**Question.** Which details does `search=` on a query listing leave open? Plan: `docs/plans/listing-search.md`. Design: `docs/web-forms.md`.

**Decision.** Made in the run, unreviewed.

- `search=` is a list literal of columns of `M`, checked the way `sort=` is: same model, a relationship field is not a column, no duplicates. Each column must be `str` or `str | None`. Any other type is an error, and so is `.desc`. `search=[]` is allowed and means there are no search columns.
- `search=` on a listing that returns a plain list is an error, as `sort=` is.
- Matching is `instr(lower(col), lower(?)) > 0`, with the text bound as a parameter. No `LIKE`, so `%` and `_` match literally. `lower()` is SQLite's, so case folding is ASCII only. A NULL column doesn't match.
- A row matches when any column matches. Its rank is the sum of `COALESCE(hit, 0)` over the columns.
- Order: rank descending first (only when a search is given), then the request's `sorts`, the declared `sort=`, the query's `order_by`, then `M.id`. This is the "best match first" rule in `web-forms.md`.
- The request key is `search`. Its value is a string or `null`. It is trimmed, and `null` or an empty string after trimming means no search. Any other JSON type is a 422.
- `search` is a known key on every listing. A non-null `search` on a listing with no `search=` columns (any plain-list listing, or a query listing without `search=`) is a 422, "this listing has no search columns", even when the text is empty.
- Internal: `Typed` gains `listing_searches`. `listing_sort` and the search check share one column-list helper. The parser, formatter and tree-sitter grammar need no change: `search=` is already a keyword setting, like `sort=`.

**Cost of reversing.** Medium. The checks are in `constructs/web/listing.rs`, the lowering in `listing_codegen.rs`, and the runtime in `runtime/src/orm_query.rs` and `web.rs`. Changing the matching rule (for example to `LIKE` or full-text search) is a runtime change in `Query::search`.

## JC-041: Listing filters= (OURO-31)

**Question.** Which details does `filters=` on a query listing leave open? Plan: `docs/plans/listing-filters.md`. Design: `docs/web-forms.md`.

**Decision.** Made in the run, unreviewed.

- `filters=` is checked like `sort=`: a list literal of columns of the listing's model; a relationship field, `.desc`, or `filters=` on a listing returning a plain list is an error. `filters=[]` means no filter columns.
- Column type decides the kind: `str` is text and enum, `int`/`float` is range, `Date` is date, `DateTime` is date by whole UTC days (compared with `julianday()`), `bool` is boolean, a payload-free enum is enum, and `T | None` adds null.
- An id column is any column typed as a model id, including self-references like `Post.reply_to: PostId | None`; only actual relationship fields are rejected. Int ids accept a JSON int or a numeric string; string ids accept only strings. Other newtypes, lists, records and payload enums have no filters, and the message lists the supported types.
- The request name is the dotted path (`author.handle`). Two columns clash if equal in snake case or camelCase. The error points at the second and labels the first.
- Wire shapes: text `{operation, value}` (`contains`/`starts_with`/`ends_with` lower both sides; `equals` is exact), enum `{values}` (empty matches nothing), range and date `{start?, finish?}` (inclusive, null is open), boolean `{value}`, null `{is_null}`. Keys follow the listing's naming. Unknown keys are problems.
- `start > finish` is reported at `[i].start`.
- Enum values are case names as stored; a wrong value is reported with the cases. An int range rejects non-integers.
- Filters are ANDed; a column may appear twice.
- `"filters": null` is treated as absent. A non-null `filters` on a listing with no filter columns is a 422.
- A request may also sort by orderable filter columns (str, int, float, Date, DateTime, ids, optionally `| None`).
- The "has no filters" check is kept but unreachable today, since every storable column type has filters.
- Internal: `Typed.listing_filters: HashMap<FuncId, Vec<(ColumnRef, FilterSpec)>>`; checker code in `constructs/web/listing_filters.rs`. No parser, formatter or tree-sitter change: `filters=` already parses as a setting.

**Cost of reversing.** Medium. The checks are in `constructs/web/listing_filters.rs`, the lowering in `listing_codegen.rs`, and the runtime in `runtime/src/web.rs` (`decode_filters`) and `orm_query.rs` (`Frag::filter`). Changing a wire shape touches the decoder, the fixtures and the guide.

## JC-042: Where the Router's dependency layer comes from (OURO-32)

**Question.** Does the Router's `dependencies=` list come from the source or from a runtime value? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- From the source. `Router(...)` takes `dependencies=` only as a literal list of dependency names; a list that isn't a literal is an error.
- The compiler numbers each `Router(...)` call and stores the number in a field it fills itself, `_site: int`. Handlers are generated once per (call site, member), and `handle` dispatches on `_site`.

**Cost of reversing.** Medium. Per-site handlers are in `constructs/web/codegen.rs` and `constructs/deps/codegen.rs`; reading the list at runtime would mean a runtime registry and give up the compile-time checks.

## JC-043: Type of a dependency name (OURO-32)

**Question.** What type does a dependency's name have when used as a value, as in `dependencies=[db_url, orm.session]`? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- `deps.Dependency`, a record with a compiler-set `_id`, so the lists type-check as `list[Dependency]`.

**Cost of reversing.** Low. The record is in `library/deps.ouro`; the compiler fills `_id`.

## JC-044: Which form parameters are dependencies (OURO-32)

**Question.** How does a form parameter decide between being decoded from the request and being a dependency? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- A parameter whose type implements `Json` is decoded. Any other typed parameter is a dependency, matched by type. Two parameters of one type get the same value.
- The JC-038 rule "at most one `Session` parameter" is gone.
- A non-Json parameter that nothing provides reports "nothing provides `T`". This replaces the old "doesn't implement Json" error.

**Cost of reversing.** Medium. The sorting is in `constructs/web/forms.rs` and `constructs/deps/layers.rs`; an explicit marker on dependency parameters would touch every form and fixture.

## JC-045: When dependencies are created (OURO-32)

**Question.** When and in what order are a request's dependencies created? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- The compiler works out each member's set ahead of time. They are created after decoding, so a 404 or 422 creates nothing.
- Order is first-need: `load`'s needs, then the handler's, depth-first. Each lending dependency's closure holds the next one, so cleanup runs in reverse.

**Cost of reversing.** Medium. The plan is built in `constructs/deps/resolve.rs` and stored in `Typed` next to `typed.groups`; the nesting is in `constructs/deps/codegen.rs`.

## JC-046: Which Outcome cleanup gets (OURO-32)

**Question.** What `Outcome` does a lending dependency's cleanup see, and when does a request commit? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- `Failed` if a dependency, `load` or the handler raised; `Ok` for a returned error record. This replaces JC-038's "roll back at 400 and above".
- So a returned error record commits. `tests/fixtures/web/pass/session_detail_action.stdout` changed because of it.
- A commit that fails stays a runtime trap.

**Cost of reversing.** Low to medium. The handler keeps its response in an outer `Option` and the borrower returns `Err` when something raised; changing the rule changes that one place and the fixtures that print commits.

## JC-047: App scope before OURO-34 (OURO-32)

**Question.** How do app-scoped dependencies work before startup and shutdown exist? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- Created on the first request that needs it and cached in a generated `thread_local!` for the life of the process. If it raises while being created, the program traps.
- An app-scoped dependency that lends is an error until OURO-34 adds shutdown.
- An app-scoped dependency that needs a request-scoped one is an error, since the cached value would keep the first request's.

**Cost of reversing.** Low. Moving creation to startup (OURO-34) changes the cache in `constructs/deps/codegen.rs`; the two errors would be lifted for lending.

## JC-048: orm.database doesn't lend (OURO-32)

**Question.** Does `orm.database` open and close its connection? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- For now it doesn't lend: `return connect(url.value)`. The runtime's `connect` returns the already-open connection for a path, so `main`'s `connect(":memory:")` and `create_tables` share a database with the app.
- `orm.ouro` adds `record DatabaseUrl(str)`; `orm.session` does `return transaction(db)`.

**Cost of reversing.** Low. Disconnecting belongs to OURO-34; `connect` is in `runtime/src/orm.rs`.

## JC-049: load= takes dependency parameters (OURO-32)

**Question.** What parameters may a group's `load=` function take? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- Dependency parameters, then the id last. This replaces `(session, id)`.
- `GroupInfo.load_session` became `load_deps: Vec<Type>`. Fixture `web/fail/load_session_not_first` became `load_id_not_last`.

**Cost of reversing.** Low. The check is in `constructs/web/forms.rs` and `constructs/orm/loads.rs`.

## JC-050: Where dependency errors are reported (OURO-32)

**Question.** On which span are missing, duplicate and looping dependencies reported? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- Missing: on the parameter that asks for it (in the member, `load` or a dependency), with labels along the chain and a label on the Router call.
- Duplicate: on the second list entry. Loop: on the dependency that closes it, with the chain in a note.
- Each Router call is checked against the groups in its `groups=` list if that is a literal, otherwise against every group.

**Cost of reversing.** Low. Messages are in `constructs/deps/resolve.rs`; the `.stderr` fixtures in `tests/fixtures/deps/fail/` change.

## JC-051: Errors a request-scoped dependency raises (OURO-32)

**Question.** What must an error raised by a request-scoped dependency look like? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- It must implement `Json` and have a `status`, using the same check as form `raises`, because it becomes the response.

**Cost of reversing.** Low. One shared check in `constructs/deps/check.rs`.

## JC-052: The deps construct folder and scope= (OURO-32)

**Question.** Where does the code live and how is `scope=` written? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- New folder `compiler/src/constructs/deps/` with fixtures in `tests/fixtures/deps/`.
- `scope=` defaults to `Scope.Request` and has to be written as `Scope.App` or `Scope.Request`; anything else is an error.

**Cost of reversing.** Low.

## JC-053: Record field default `[]` (OURO-32)

**Question.** May a record field default be an empty list? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- Yes. It was needed for `Router.dependencies: list[Dependency] = []`.

**Cost of reversing.** Low. A small relaxation in the record field check.

## JC-054: orm parameters renamed to tx (OURO-32)

**Question.** How do programs name a `session` parameter when `orm.session` is also a name? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- Names can't be shadowed, so the `orm` library's own parameters named `session` were renamed to `tx`.
- Programs use `import orm` and write `orm.session` and `orm.database` in lists, so their own parameters can stay `session`.

**Cost of reversing.** Low. `library/orm.ouro` and the examples change.

## JC-055: Fixtures removed with the old rule (OURO-32)

**Question.** Which fixtures went away with JC-038's built-in Session rule? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- Removed: `web/fail/session_twice`, `web/fail/load_two_parameters`, `web/trap/no_database`.
- `web/fail/load_session_not_first` became `load_id_not_last`.

**Cost of reversing.** None; they tested rules that no longer exist.

## JC-056: Formatter and blank lines after a dependency docstring (OURO-32)

**Question.** Does the formatter keep a blank line between a dependency's docstring and its first statement? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- No. It drops it. Not fixed in this run.

**Cost of reversing.** Low. A formatter case in `constructs/web/fmt.rs`; `tests/fmt/deps.*` would change.

## JC-057: Router site numbers (OURO-32)

**Question.** How do the checker and codegen agree on a `Router(...)` call's number? Plan: `docs/plans/deps.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- By the call's start position, since both see the same source.

**Cost of reversing.** Low. A different key (such as an id from the parser) would touch `constructs/deps/layers.rs` and codegen.

## JC-058: Typing `guards=` lists (OURO-33)

**Question.** How is a `guards=` list typed? Plan: `docs/plans/guards.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- `web.ouro` has `record Guard: _id: int`, and `Router` has `guards: list[Guard] = []`. Like `dependencies=`, the list must be a literal list of top-level `def` names. Codegen emits `Guard(_id=<FuncId>)`.

**Cost of reversing.** Low. A different representation touches `constructs/guards/check.rs` and codegen.

## JC-059: What a guard is (OURO-33)

**Question.** What may a guard look like? Plan: `docs/plans/guards.md`. Design: `docs/serve.md`.

**Decision.** Made in the run, unreviewed.

- It returns `None`, has every parameter typed and no defaults. Every parameter is injected, `Json` ones included, so a guard never reads the body. What it raises implements `Json` and has a `status` (the check forms use for `raises`).
- "Every parameter typed" and "no defaults" are enforced but unreachable today: plain `def`s already require types and forbid defaults at parse time.

**Cost of reversing.** Low. Rules in `constructs/guards/check.rs`.

## JC-060: Order of checks in a handler (OURO-33)

**Question.** Where do guards run? Plan: `docs/plans/guards.md`. Design: `docs/web-forms.md`.

**Decision.** Made in the run, unreviewed.

- Decode (422), guards (Router's, group's, member's, each in list order), then `load`, `available=`, `disabled=`, the body. A guard that raises gives cleanup `Outcome.Failed`.
- Dependencies in the plan are still all created before the guards run, so a failing dependency raises before any guard. Guards precede only `load`, `available`, `disabled` and the body.

**Cost of reversing.** Medium. Creating dependencies on first need inside the guard chain would change `constructs/deps/codegen.rs`.

## JC-061: A guard listed twice (OURO-33)

**Question.** What if a guard is listed at more than one layer? Plan: `docs/plans/guards.md`.

**Decision.** Made in the run, unreviewed.

- It runs once, at the outermost place. Not an error.

**Cost of reversing.** Low. The chain is built in `constructs/deps/resolve.rs`.

## JC-062: `Request` as a dependency (OURO-33)

**Question.** Where does `Request` come from for dependencies, guards and handlers? Plan: `docs/plans/guards.md`.

**Decision.** Made in the run, unreviewed.

- It acts as an outermost request-scoped provider below the Router layer, so a listed dependency returning `Request` replaces it. Asking for it from an app-scoped dependency gives the existing "app needs request" error.

**Cost of reversing.** Low. `constructs/deps/resolve.rs` and `codegen.rs`.

## JC-063: `header` and `bearer` (OURO-33)

**Question.** How are `Request.header()` and `bearer()` written? Plan: `docs/plans/guards.md`.

**Decision.** Made in the run, unreviewed.

- `Request` gains `headers: list[tuple[str, str]] = []`. `header(name)` ignores case and returns the first value or `None`. `bearer()` splits `Authorization` on spaces, checks the scheme ignoring case, and returns the token or `None`.
- Both are written in Ouro in `web.ouro` with no runtime helper.

**Cost of reversing.** Low. Move them to `runtime/src/` if Ouro's string support gets in the way.

## JC-064: What goes in the error list (OURO-33)

**Question.** What does an endpoint's error list contain? Plan: `docs/plans/guards.md`.

**Decision.** Made in the run, unreviewed.

- `ValidationError` 422 if it decodes input; what its guards, request-scoped dependencies and `load` raise; `ActionUnavailable` 403 and `ActionDisabled` 409 when `available=` or `disabled=` is set; what the handler raises plus error records in its return union with a `status`. The unmatched-route 404 and the 500 are left out. Deduplicated across Router sites, sorted by status then name.
- It reads handler return unions only as `None | E`, and counts a status only when it is an int-literal default on the error record.

**Cost of reversing.** Low. `constructs/guards/errors.rs`.

## JC-065: Hover shows the union across Router sites (OURO-33)

**Question.** Which guards and errors does member hover show when several Routers serve one member? Plan: `docs/plans/guards.md`.

**Decision.** Made in the run, unreviewed.

- The union of guards and errors across every Router site serving the member.
- Hover on `guards=` inside `Router(...)` isn't special-cased; only group and member settings get setting hover, same as `dependencies=`.

**Cost of reversing.** Low. `constructs/guards/lsp.rs` and `constructs/web/lsp.rs`.

## JC-066: `available=` and `disabled=` (OURO-33)

**Question.** Does OURO-33 change `available=` and `disabled=`? Plan: `docs/plans/guards.md`.

**Decision.** Made in the run, unreviewed.

- No. They were already enforced (`constructs/web/codegen.rs`); only fixtures were added.

**Cost of reversing.** None.

## JC-067: Where `serve` listens (OURO-34)

**Question.** Where does `serve` bind, and what does it print? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- Binds `127.0.0.1`; `port=0` picks a free port.
- Prints `listening on http://127.0.0.1:<port>` and flushes.
- A port that can't be bound traps (see JC-074).

**Cost of reversing.** Low. `runtime/src/server.rs`.

## JC-068: Server limits and refusals (OURO-34)

**Question.** What does the server limit, and what does it answer? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- Headers 16 KiB (431); bodies 1 MiB, checked against `Content-Length` before reading (413).
- Read and write timeouts of 10 s; a read timeout answers 408 if it can.
- Any `Transfer-Encoding` gets 411; a malformed request line or header gets 400.
- Responses the server makes itself have empty bodies.

**Cost of reversing.** Low. Constants in `runtime/src/server.rs`.

## JC-069: Routing and response headers (OURO-34)

**Question.** What does the server do to the request path and the response? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- The query string is removed before routing; header names are passed as sent.
- Responses carry `Content-Length` and `Connection: close`, plus `Content-Type: application/json` when there is a body.

**Cost of reversing.** Low. `runtime/src/server.rs`.

## JC-070: A raising app-scoped dependency at startup (OURO-34)

**Question.** What happens when an app-scoped dependency raises while `serve` starts? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- Lenders already created are cleaned up with `Outcome.Failed`, then the program traps at the dependency's declaration (exit 101), before anything listens.

**Cost of reversing.** Low. `constructs/web/serve.rs`.

## JC-071: Ctrl-C (OURO-34)

**Question.** How does the server stop? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- A SIGINT handler (`#[cfg(unix)]`) sets an `AtomicBool` and resets SIGINT to default, so a second Ctrl-C kills the process.
- `accept` is non-blocking and polled every 50 ms.
- After shutdown `serve` returns to `main` normally.

**Cost of reversing.** Low. `runtime/src/server.rs`.

## JC-072: App-scoped `lends` is allowed (OURO-34)

**Question.** Can an app-scoped dependency lend? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- Yes. `serve` creates it at startup and cleans it up at shutdown.
- A non-lending app-scoped dependency can still be created lazily through `handle` without `serve`. A lending one traps there: "the app-scoped `x` lends, so only `serve` can create it".

**Cost of reversing.** Low. `constructs/deps/check.rs` and `codegen.rs`.

## JC-073: `orm.database` stays non-lending (OURO-34)

**Question.** Does `orm.database` lend and disconnect at shutdown? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- No. It stays a plain app-scoped dependency; lending and disconnecting is out of scope.

**Cost of reversing.** Low. `orm` library.

## JC-074: Bind failure traps at the `serve` stub (OURO-34)

**Question.** Where is a port that can't be bound reported? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- At the declaration of `serve` in `web.ouro`, not the user's call site, because the stub can't see its caller. The orm stubs do the same.

**Cost of reversing.** Medium. Needs the call site passed into the stub.

## JC-075: Startup and shutdown raises trap at the dependency (OURO-34)

**Question.** How is an app-scoped dependency that raises reported? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- Traps with "the app-scoped dependency `x` raised" at its declaration. A lender raising during shutdown traps the same way.

**Cost of reversing.** Low. `constructs/web/serve.rs`.

## JC-076: More 400s, and silence (OURO-34)

**Question.** What else does the server answer 400 to? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- Disagreeing duplicate `Content-Length` headers, and a connection closed mid-request.
- A client that sends nothing gets no response.

**Cost of reversing.** Low. `runtime/src/server.rs`.

## JC-077: Plain `signal()` for Ctrl-C (OURO-34)

**Question.** Which call installs the handler? Plan: `docs/plans/serve-http.md`.

**Decision.** Made in the run, unreviewed.

- `signal()` declared in `server.rs`, not the Linux-only `sigaction` externs in `runtime/src/lib.rs`, so it works on macOS.

**Cost of reversing.** Low. `runtime/src/server.rs`.

## JC-078: How the chirp example differs from the sketch (OURO-37)

**Question.** Where does `examples/chirp` depart from `web-forms.md`, `orm.md` and `serve.md`? See its README.

**Decision.** Made in the run, unreviewed.

- Dependencies are on the groups, not the `Router`, so each group module checks on its own; "nothing provides" without a `Router` is deliberate. So `config.database_url` is `":memory:"` and the tests don't swap it.
- Tests seed through `connect(":memory:")`, which shares the connection with the app.
- Timestamps are dropped from the schemas, and docstrings on forms are dropped.
- `sort=` and `search=` now accept a model's id column. Fix in `compiler/src/constructs/web/listing.rs`, fixture `tests/fixtures/web/pass/listing_sort_id.ouro`.

**Cost of reversing.** Low. Mostly the example's files; the listing fix is small.
