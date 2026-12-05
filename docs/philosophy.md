# Philosophy

Ouro is a statically typed, functional language that reads like Python. It
takes ML's semantics (immutable values, algebraic data types, exhaustive
`match`), Python's readability, Rust's speed and safety, and, eventually,
the extensibility of Racket, where a library can add its own keywords. It is
built for platform code: ledgers, actions, catalogs, and the domain rules that
plug into them.

This document explains why Ouro is the way it is. How it behaves is in
`guide.md`, which is tested. Planned work lives in tt tickets.

## Principles

### 1. If it compiles, it doesn't crash

This is the core thesis, and every other choice is checked against it. If an
operation can fail, the type says so (`T | None`, `raises`), or the compiler
rejects the program. A design that assumes success and throws at runtime loses
to one that fails at compile time.

A runtime failure is acceptable only when the program is correct as written
but its data has gone outside the bounds it was designed for. Then the program
stops; it never carries on with a wrong answer. The accepted list is short:
integer overflow, stack exhaustion, running out of memory, and (for now)
integer division by zero.

So `xs[i]` is `int | None`, not an index error. `==` needs an `Eq` type, so
comparing two functions is a compile error rather than a runtime crash.
`main` can't raise, so every error is handled somewhere.

### 2. The compiler carries the complexity

When a design trades the user's ceremony against compiler work, the compiler
does the work, as long as the static guarantees stay as strong.

Errors are the clearest case. Ouro has Python's `raise`, `try` and `except`,
and a call that can raise passes its errors up on its own. The compiler checks
every error is declared or handled, and lowers it all to typed results. The
user never writes `Ok(...)` or `except e: return Err(e)`. The same idea gives
tail calls compiled to loops, inferred local types, inferred lambda parameter
types, and editors that highlight calls that can raise.

### 3. Readable to anyone who knows Python

Ouro borrows Python's syntax wherever the meaning is the same: `def`,
indentation, keyword arguments, comprehensions, f-strings, `raise`/`try`,
`from x import y`. A Python reader should be able to follow an Ouro file
without a manual.

It departs from Python only when Python's meaning would break principle 1, or
when the Python form is clumsy for a functional language. No truthiness,
because conditions must be `bool`. No negative indexing, because it hides
off-by-one bugs. Lambdas are `fn(x) => expr`, because they get used a lot.
When a Python habit doesn't work in Ouro, the error says what to write
instead: `while` points to recursion, `+=` explains that bindings don't
change.

### 4. Values don't change

Values are immutable and bindings can't be reassigned. Things that change over
time are modeled by passing new values forward: applying a posting returns a
new ledger, and the app hands that to the next step. `replace(record, f=v)`
makes an updated copy.

Many other choices follow from this. Closures are simple, because there is
nothing mutable to capture. Narrowing is reliable, because a checked field
can't change behind your back. There is no `for` or `while`: iteration is
recursion, comprehensions, and list methods.

### 5. Model the data exactly

The types should make invalid states impossible to write. A record says what
is stored, its properties say what can be computed, and its constructors say
which values are valid. Lifecycle state is a variant in one field
(`Approved(on: Date)`), not a status flag next to a date that might be
`None`. An `InvoiceId` is never an `OrderId`, and neither silently becomes a
`str`. Optional means `T | None`, and you check it before you use it.

### 6. Say it explicitly where it matters

Ouro is explicit at the points where hidden behavior causes bugs. Functions
`return` explicitly; a value is never "whatever the last line was". A result
you don't use is discarded with `_ = f()`, so a failing call can't vanish.
Conversions between types are written out. Importing a module never registers
anything; apps build their catalogs by hand. A record opts into `Eq`.

Explicit is not the same as verbose. When the compiler can work something out
without hiding a decision from the reader, it should (principle 2).

### 7. Ouro is its own language

Rust is an invisible backend. Users never see, name, or call Rust, and
diagnostics always point at Ouro source. HTTP, JSON, I/O, and the runtime come
from Ouro's own standard library. Rust interop is out of scope. The reason is
that a language you have to understand through another language isn't really
a language.

### 8. Platforms are extended, not configured

A platform author declares a `contract`: the hooks an extension must supply,
their types, and their defaults. Behavior every implementation must share is
an ordinary function outside the contract, so nobody can override it. An
implementation is a named, stateless `module ... implements`. Later, libraries
will define their own declaration keywords (like `posting` and `action`) that
expand into typed code, with diagnostics pointing at the declaration the user
wrote.

### 9. Grow from real programs

Features arrive when real programs need them, not because other languages
have them. The examples are the test. When several of them reach for the same
missing thing (sorting by a field, function values), it gets built. Until
then, the smallest design that works wins, and decisions marked "for now" are
expected to change.

## When principles conflict

In order: runtime safety, then readability, then less for the user to write,
then a simpler compiler.

## Ruled out, and why

- **Universal structural equality.** It crashes at runtime on values that
  can't be compared. `Eq` is opt-in and checked.
- **`==` on `float`, for now.** `NaN != NaN` breaks what `Eq` promises.
- **`Result`, `Ok`, `Err`, `?`.** That's plumbing the user would write over and
  over. Typed `raise`/`except` gives the same guarantees.
- **Unwinding, `finally`.** Errors return early, so nothing unwinds. A value
  that needs closing is lent (`-> T lends`, then `yield`), and the cleanup sits
  next to the setup.
- **Generators that change as you read them.** A cursor you can read twice
  gives a silently empty answer the second time. Lazy sequences, if they
  come, will be values that run from the start every time.
- **Truthiness.** `if xs:` hides whether you meant "not empty" or "not None".
- **Negative indexing.** It turns off-by-one bugs into wrong answers.
- **Mutable variables, `while`, `for`.** See principle 4.
- **Implicit returns.** You should see where a function's value comes from.
- **Shadowing, for now.** A reused name is more often a mistake than a choice.
- **Silent integer wraparound.** Overflow traps; wrapping is a named function.
- **Implicit `int`/`float` mixing and implicit conversions.** See principle 5.
- **Automatic currying.** It conflicts with keyword and default arguments and
  makes type errors hard to read. A lambda does the same job.
- **Registration on import.** Catalogs are built where you can see them.
- **Rust interop.** See principle 7.

## Still open

- Whether effects (I/O, clock, network) should be tracked, for example by
  passing I/O in as parameters, so the language can enforce rules like
  "posting rules can't query the database".
- Whether Ouro needs a float type with total equality.
- How library-defined keywords look, and how editors tell them apart from the
  language's own.
