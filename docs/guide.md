# The Ouro guide

Ouro is a statically typed, functional language with Python's syntax. If you
write Python, most of what you see here will look familiar. The differences
come from one idea: **the compiler should catch what Python would only catch
at runtime.** There are no `None` surprises, no surprise exceptions (every error a function can
raise is in its signature), and no mutation, so
the compiler can check nearly everything before the program runs.

This guide has five parts:

1. [Quick start](#1-quick-start): build the tool, run a program, set up an editor.
2. [Ouro for Python programmers](#2-ouro-for-python-programmers): a tour by example.
3. [What's different from Python](#3-whats-different-from-python): one table of "do this instead".
4. [Built-in reference](#4-built-in-reference): every built-in function, and the format-spec grammar.
5. [Runtime failures](#5-runtime-failures): the few ways a correct program can still stop.

Every program in this guide is checked by the test suite, and every program
followed by an *output* block is run and its output compared. If you copy a
program, it works.

## 1. Quick start

### Install

You need a Rust toolchain (`cargo`), because `ouro` builds your program into a
native binary through it. From a checkout of this repository:

```sh
cargo build --release
```

The `ouro` binary lands at `target/release/ouro`. Put that directory on your
`PATH`, or copy the file somewhere that is. (Day to day you can also use
`cargo run -q -p ouro -- run file.ouro` from the checkout.)

### The commands

```sh
ouro run hello.ouro          # check, compile and run (the first run of a program takes a moment)
ouro check hello.ouro        # report errors and warnings only; nothing is built
ouro fmt hello.ouro          # format in place; takes a file or a directory
ouro fmt --check src/        # list files that would change, change nothing
ouro build hello.ouro -o hello   # write the binary and don't run it
ouro <command> --help        # usage for one command
```

Errors point at your source, with a line, a column and usually a note on how
to fix it. `ouro` exits with 0 on success, 1 when the program has errors, 2 for
bad usage or an unreadable file, and 101 when a running program hits a
[runtime failure](#5-runtime-failures).

### What a program needs

A program is a file with a function named `main`, which takes nothing and
returns `None`:

```ouro
def main() -> None:
    print("hello, ouro")
```

```output
hello, ouro
```

`ouro run` and `ouro build` need `main`. `ouro check` doesn't, so a library
file with no entry point checks fine.

A program that needs several files puts them in one directory and imports
them from each other (see [Modules](#modules-imports-and-private)). Run the
file that has `main`. The `examples/` directory has complete programs of every
size; start with `examples/collatz` and `examples/primes`.

### Editor setup

Neovim (0.12 or later) gets highlighting, indentation, folding, live
diagnostics, hover (`K` shows a name's type), go-to-definition (`CTRL-]`),
highlighting of calls that can raise (hover on one says `can raise A | B`) and
format on save. The setup is three steps: build the tree-sitter parser with
`make -C editors/tree-sitter-ouro`, add `editors/nvim` to your runtime path
and call `require('ouro').setup()`, and have `ouro` on your `PATH` for the
language server. The exact lines are in `editors/nvim/README.md`.

Any editor that speaks the language server protocol can run `ouro lsp`. It
reports calls that can raise as semantic tokens (type `function`, modifier
`raises`), since such calls have no marker in the source.

## 2. Ouro for Python programmers

### Values and types

Bindings are `name = value`. Types are inferred for locals and **written for
function parameters and return types**. A binding can't be reassigned and can't
reuse a name that is already visible (no shadowing).

```ouro
def main() -> None:
    count = 3                  # int
    price = 4.5                # float
    name = "ouro"              # str
    ready = count > 2          # bool
    total: float = price * float(count)
    print(f"{name}: {count} items, {total} total, ready={ready}")
```

```output
ouro: 3 items, 13.5 total, ready=True
```

The built-in types are `int` (64-bit), `float` (64-bit IEEE), `bool`, `str`,
`None`, `list[T]` and `tuple[A, B]`. There is no implicit mixing of `int` and
`float`: write `float(n)` or `int(x)` (which truncates toward zero, like
Python).

Operators are Python's: `+ - * ** // % /`, `== != < <= > >=`, `and or not`,
`in` / `not in` on lists, and `a if cond else b`. Conditions must be `bool`
(there is no truthiness: write `n != 0`, `s != ""`, `len(xs) > 0`). Two
differences are worth learning now:

- `/` is float division only, and `//` is integer division only. `//` and `%`
  floor, as in Python.
- `==` doesn't work on `float` (because `nan == nan` is false). Compare with
  `<` and `>`, or check that the difference is small.

```ouro
def main() -> None:
    print(7 // 2)
    print(-7 // 2)
    print(-7 % 3)
    print(7.0 / 2.0)
    print(2 ** 10)
    print("-" * 8)
```

```output
3
-4
2
3.5
1024
--------
```

`print` takes `int`, `float`, `bool`, `str`, and optionals of those. It does
**not** take lists, tuples or records: turn them into text first (see
[`join`](#join) and [comprehensions](#list-comprehensions)). Several arguments
are separated by a space.

### `int | None` and `except`

A value that might be missing has type `T | None`. The compiler makes you deal
with it before you use it as a `T`, so there is no `AttributeError: 'NoneType'`.
`x is None` and `x is not None` narrow the type, and the narrowing survives an
early return.

```ouro
def nth_word(text: str, i: int) -> str | None:
    words = split(strip(text), " ")
    return words[i]

def shout(text: str) -> str:
    word = nth_word(text, 1)
    if word is None:
        return "(nothing)"
    return word + "!"

def main() -> None:
    print(shout("hello world"))
    print(shout("hello"))
    print(nth_word("a b", 0))
    print(nth_word("a b", 5))
```

```output
world!
(nothing)
a
None
```

Indexing is the usual source of `T | None`:
`xs[i]` is `None` when `i` is out of range, and a negative index is also
`None` (there is no Python-style `xs[-1]`).

`except` is the short way to say "use the value, or leave the function". It
evaluates the expression once. If there is a value it binds the name. If not,
it runs the indented block, which must leave the function (`return`):

```ouro
def second_double(xs: list[int]) -> int:
    x = xs[1] except:
        return 0
    return x * 2

def main() -> None:
    print(second_double([5, 7]))
    print(second_double([5]))
```

```output
14
0
```

A one-line block works too: `x = xs[1] except: return 0`. On a call that can
raise, `except` handles its errors instead (see
[Errors](#errors-raises-raise-tryexcept)).

`except` only exists as the tail of a binding (`x = expr except: ...`). It is
not an operator, so `return xs[i] except: 0` and `print(f(x) except: 0)` are
errors. Bind first, then use the name:

```ouro
def pick(xs: list[int], i: int) -> int:
    x = xs[i] except: return 0
    return x

def main() -> None:
    print(pick([5, 7], 1))
    print(pick([5, 7], 9))
```

```output
7
0
```

### f-strings and format specs

f-strings work as in Python, with a small, strict set of format specs. Each
one produces exactly the text Python would, and anything else is an error
at compile time (never a surprise at runtime).

```ouro
def main() -> None:
    n = 1234567
    x = 3.14159
    name = "ann"
    print(f"{n:,}")
    print(f"[{n:>12,}]")
    print(f"[{name:<6}]")
    print(f"[{name:>6}]")
    print(f"{5:03}")
    print(f"{x:.2f}")
    print(f"[{x:>8.1f}]")
    print(f"{{braces}} and {n + 1}")
```

```output
1,234,567
[   1,234,567]
[ann   ]
[   ann]
005
3.14
[     3.1]
{braces} and 1234568
```

Format specs work on strings as well as numbers, so `{s:>40}` right-aligns a
string in a 40-column field (and `{s:<40}` left-aligns it):

```ouro
def main() -> None:
    names = ["ab", "cde"]
    print(join([f"{s:>8}|" for s in names], "\n"))
```

```output
      ab|
     cde|
```

The full grammar is [in the reference](#format-specs). Inside the braces of an
f-string you can't reuse the f-string's own quote character: write
`f"{f(x, 'a')}"`, not `f"{f(x, "a")}"`.

### Functions and tail recursion instead of loops

There is no `while` and no `for` statement. You repeat things with recursion,
or build lists with [comprehensions](#list-comprehensions). A function
that calls **itself** in `return` position, as in `return go(n - 1, ...)`, is
compiled to a loop, so it uses no stack and can run for as many steps as you like.

Functions return explicitly: the last expression is never the value. Every
path that returns a value must reach a `return`.

```ouro
def factorial(n: int, acc: int) -> int:
    if n <= 1:
        return acc
    return factorial(n - 1, acc * n)

def collatz_steps(n: int, steps: int) -> int:
    if n == 1:
        return steps
    return collatz_steps(n // 2 if n % 2 == 0 else 3 * n + 1, steps + 1)

def main() -> None:
    print(factorial(10, 1))
    print(collatz_steps(27, 0))
    print(factorial(20, 1))
```

```output
3628800
111
2432902008176640000
```

(The accumulator argument, `acc`, is how a loop variable looks when there are
no mutable variables.) A function that is **not** a self tail call, such as
`return 1 + deep(n - 1)`, uses stack for each level; going too deep is a
[runtime failure](#5-runtime-failures).

When a loop has an effect rather than a result, recurse over a list with
`match`:

```ouro
def show_all(names: list[str]) -> None:
    match names:
        case []:
            return
        case [first, *rest]:
            print(f"- {first}")
            return show_all(rest)

def main() -> None:
    show_all(["ann", "bo", "cy"])
```

```output
- ann
- bo
- cy
```

A function with no result (`-> None`) may reach the end of its body.

### List comprehensions

`[expr for x in xs if cond]` works as in Python, including several `for`
clauses. This is how you transform and filter, and how you build a table to
print:

```ouro
def row(i: int) -> str:
    return f"{i:>3} {i * i:>5}"

def main() -> None:
    squares = [i * i for i in range(6)]
    evens = [s for s in squares if s % 2 == 0]
    print(f"{len(squares)} squares, {sum(evens)} is the sum of the even ones")
    pairs = [(a, b) for a in range(4) for b in range(4) if a < b]
    print(len(pairs))
    print(join([row(i) for i in range(1, 4)], "\n"))
```

```output
6 squares, 20 is the sum of the even ones
6
  1     1
  2     4
  3     9
```

Lists are immutable. `xs + ys` makes a new list, and `x in xs` tests
membership (for types that support `==`). An empty list literal needs a type
from its context: `empty: list[int] = []`.

### Lambdas and list methods

Functions are values. `fn(x) => expr` is a lambda: the parentheses are always
there, and the body is one expression (anything longer is a `def`, which is a
value too). A lambda's parameter types come from where it is used, as for
`s` in `students.filter(fn(s) => ...)`; where nothing says what a parameter
is, write it (`fn(s: Student) => s.total`, with an optional `-> T` before the
`=>`). A lambda can use any name in scope. Lists have a few methods that take
functions; each returns a new value and they chain:

```ouro
record Student:
    name: str
    total: float

def label(s: Student) -> str:
    return f"{s.name}: {s.total:.1f}"

def main() -> None:
    students = [
        Student(name="ada", total=92.5),
        Student(name="bo", total=48.0),
        Student(name="cy", total=92.5),
        Student(name="di", total=71.0),
    ]
    passing = students.filter(fn(s) => s.total > 50.0).map(fn(s) => s.name)
    print(join(passing, ", "))
    ranked = students.sorted(key=fn(s) => (-s.total, s.name))
    print(join(ranked.map(label), "\n"))
    print(students.fold(0.0, fn(acc, s) => acc + s.total))
    print(students.any(fn(s) => s.total < 50.0))
    print(students.all(fn(s) => s.total < 50.0))
    best = students.find(fn(s) => s.total > 90.0)
    if best is not None:
        print(best.name)
```

```output
ada, cy, di
ada: 92.5
cy: 92.5
di: 71.0
bo: 48.0
304.0
True
False
ada
```

Inside brackets, a chain of two or more method calls that is too long for
one line breaks before every `.`, one call per line (the formatter never adds
the parentheses):

```ouro
def main() -> None:
    scores = [72, 95, 38, 88, 61, 100, 54]
    curved = (
        scores
        .filter(fn(x) => x >= 50)
        .map(fn(x) => x + 5)
        .filter(fn(x) => x < 100)
        .sorted()
    )
    print(len(curved))
    print(curved[0])
```

```output
4
59
```

A function's type is `fn(A, B) -> R`, so a function can take one, return one,
and a lambda can capture what is in scope:

```ouro
def adder(n: int) -> fn(int) -> int:
    return fn(x) => x + n

def twice(f: fn(int) -> int, x: int) -> int:
    return f(f(x))

def main() -> None:
    print(twice(adder(3), 10))
    print(twice(fn(x) => x * x, 3))
```

```output
16
81
```

A function type lists the errors its functions can raise, as `fn(str) -> int
raises BadNumber`. A lambda's `raises` is inferred from its body, and a list
method raises what its callback raises, so `texts.map(parse)` raises what
`parse` does:

```ouro
record BadNumber:
    text: str

def parse(text: str) -> int raises BadNumber:
    n = parse_int(text) except:
        raise BadNumber(text=text)
    return n

def total(texts: list[str]) -> int raises BadNumber:
    return texts.map(parse).fold(0, fn(acc, n) => acc + n)

def main() -> None:
    try:
        print(total(["1", "2", "3"]))
        print(total(["4", "x"]))
    except BadNumber(text=t):
        print(f"not a number: {t}")
```

```output
6
not a number: x
```

The rules, briefly:

- The methods are `map(f)`, `filter(f)`, `fold(init, f)`, `sorted()`,
  `sorted(key=f)`, `any(f)`, `all(f)` and `find(f)`. The callbacks run in list
  order, and `any`, `all` and `find` stop at the first element that decides.
- `fold(init, fn(acc, x) => ...)` takes the starting value first, because it
  fixes the accumulator's type. To start from `None` or `[]`, state the
  result type: `best: int | None = xs.fold(None, fn(acc, x) => ...)`.
- `key=` is keyword-only, and keys are `int`, `float`, `str`, `Date`, `DateTime`, a
  record that wraps one of those, or tuples of them (compared item by item). The sort is
  stable. There is no `reverse=`: negate a number, `key=fn(s) => -s.total`.
- `Record.method` is a function that takes the record first, so
  `students.map(Student.average)` works. A top-level `def`, by name or as
  `mod.f`, is a function value too.
- Functions can't be compared with `==` or printed.
- Generic functions, built-ins such as `len`, and bound methods
  (`s.average` without a call) aren't values yet; wrap them in a lambda:
  `fn(x) => len(x)`.

### Top-level constants

A name bound at the top of a file, outside any function, is a constant. It
can be any expression: a literal, a list, arithmetic on other constants, or a
call to your own functions. Its type is inferred (write `NAME: str = "x"` if
you want to state it), and it can't be rebound. Constants and functions can
be used before the line that defines them, so order doesn't matter.

```ouro
RATE = 5
LIMITS = [10, 20, 30]
TOP = sum(LIMITS) + RATE
LABEL: str = f"top is {TOP}"

def main() -> None:
    print(LABEL)
    print(RATE * 2)
```

```output
top is 65
10
```

### Searching and filtering without `for`

There is no `for` statement, but the same jobs are short. "Is there one that
matches?" is `any`, "do they all match?" is `all`, and "which one?" is `find`,
which returns `T | None`. All three stop at the first element that decides the
answer:

```ouro
def main() -> None:
    xs = [4, 5, 6]
    print(xs.any(fn(x) => x < 0))
    print(xs.all(fn(x) => x > 0))
    print(xs.find(fn(x) => x > 4))
    print(xs.find(fn(x) => x > 9))
```

```output
False
True
5
None
```

A scan that needs more than a yes-or-no test, such as finding an *index*, is a
tail-recursive function over `match xs: case [x, *rest]:`.

To drop the `None`s from a `list[int | None]`, filter with `is not None`. The
comprehension's element is then an `int`:

```ouro
def present(xs: list[int | None]) -> list[int]:
    return [x for x in xs if x is not None]

def main() -> None:
    print(sum(present([1, None, 3])))
```

```output
4
```

A comprehension's `for` binds one name, so it can't take a tuple apart
(`for (w, h) in sizes` is an error). Let the comprehension bind the whole
tuple and call a helper that unpacks it with `match`:

```ouro
def area(t: tuple[int, int]) -> int:
    match t:
        case (w, h):
            return w * h

def main() -> None:
    sizes = [(2, 3), (4, 5)]
    print(sum([area(t) for t in sizes]))
```

```output
26
```

### Records and `replace`

A `record` has named, typed fields. Records are immutable and nominal: two
records with the same fields are different types. You always construct them
with **named** arguments, and `replace` makes a changed copy. Fields can have
constant defaults. A record can have methods and computed properties.

```ouro
record Account:
    owner: str
    balance: int
    currency: str = "USD"

    property rich(self) -> bool:
        return self.balance > 1000000

    def describe(self) -> str:
        return f"{self.owner} has {self.balance} {self.currency}"

def deposit(acct: Account, cents: int) -> Account:
    return replace(acct, balance=acct.balance + cents)

def main() -> None:
    a = Account(owner="ann", balance=500)
    b = deposit(a, 250)
    print(a.describe())
    print(b.describe())
    print(b.rich)
```

```output
ann has 500 USD
ann has 750 USD
False
```

`a.describe()` and `Account.describe(a)` are the same call. Records aren't
printable and don't support `==` unless you write `record Account implements Eq:`.
That gives field-by-field equality, and the compiler checks every field can be
compared.

#### Docstrings

A record's docstring is the first line of its body. A field's docstring goes on
the next line, indented one level deeper than the field. Docstrings are
documentation only: hovering a name in the editor shows them, and the program
behaves as if they weren't there. `"""` is not a string literal anywhere else.

```ouro
record Signup:
    """A sign-up form."""
    handle: str
        """Shown as @handle."""
    age: int = 18

def main() -> None:
    s = Signup(handle="lin")
    print(s.handle, s.age)
```

```output
lin 18
```

### Enums and `match`

One `enum` covers plain enumerations, variants that carry data, and generic
types. In an expression you qualify the variant (`Shape.Circle(...)`). In a
`match` pattern you don't: a capitalized name is a variant and a lowercase name
binds a value. The compiler requires every variant to be handled, and rejects a
case that can never match.

```ouro
enum Shape:
    Circle(radius: float)
    Rect(width: float, height: float)
    Empty

def area(s: Shape) -> float:
    match s:
        case Circle(r):
            return 3.0 * r * r
        case Rect(w, h):
            return w * h
        case Empty:
            return 0.0

def label(s: Shape) -> str:
    match s:
        case Rect(w, h) if w > h:
            return "wide"
        case Circle(_) | Empty:
            return "round or nothing"
        case Rect(_, _):
            return "tall or square"

def main() -> None:
    print(area(Shape.Rect(width=2.0, height=3.0)))
    print(area(Shape.Circle(radius=2.0)))
    print(label(Shape.Rect(5.0, 3.0)))
    print(label(Shape.Empty))
```

```output
6.0
12.0
wide
round or nothing
```

`match` works on anything: numbers, strings, lists (`case []:` and
`case [first, *rest]:`), tuples (`case (a, b):`), nested patterns, `A | B`
patterns, and guards with `if`. `case other:` or `case _:` matches whatever is
left. Like every statement, a `match` in which every arm returns is the end of
the function, so nothing may follow it.

`pass` is a statement that does nothing. Use it where a block needs a body but
there is nothing to do, such as the arm of a `match` you want to ignore:

```ouro
def note(n: int) -> None:
    match n:
        case 0:
            print("zero")
        case _:
            pass

def main() -> None:
    note(0)
    note(5)
    print("done")
```

```output
zero
done
```

Add `implements Eq` to an enum to compare values with `==`.

### Errors: `raises`, `raise`, `try`/`except`

Ouro has Python's `raise`, `try` and `except`, with one difference: errors
are typed, and a function lists the ones it can raise. An error is a value of
a `record` or `enum` you declare (not a string). A function without `raises`
can't fail.

```ouro
enum AgeError:
    NotANumber(text: str)
    Negative

def parse_age(text: str) -> int raises AgeError:
    n = parse_int(text) except:
        raise AgeError.NotANumber(text)
    if n < 0:
        raise AgeError.Negative
    return n

def years_to(target: int, text: str) -> int raises AgeError:
    return target - parse_age(text)

def report(target: int, text: str) -> str:
    try:
        return f"{years_to(target, text)} years to go"
    except NotANumber(text=t):
        return f"error: not a number: {t}"
    except Negative:
        return "error: negative age"

def main() -> None:
    print(report(65, "40"))
    print(report(65, "forty"))
    print(report(65, "-3"))
```

```output
25 years to go
error: not a number: forty
error: negative age
```

The rules, in the order you meet them:

- `raises` follows the return type: `-> int raises ParseError | RangeError`
  lists a set of error types. It must be exact: listing a type the body can't
  raise is an error.
- A call to a function that can raise is written like any other call. There is
  no marker, and no `?`: its errors pass up on their own. The compiler checks
  that every error that can leave a function is in its `raises`, and reports
  the call that breaks the rule.
- `try:` is followed by one or more `except` clauses, and there is no `else`
  and no `finally`. An `except` can name a type (`except ParseError:`), a case
  (`except NotANumber(text=t):`), a case with a guard, or several with `|`;
  `except e:` names the error when only one type can reach it, and bare
  `except:` catches everything. A type that your clauses don't fully handle
  passes up and must be in the function's `raises`.
- A bare `raise` inside an `except` block raises the same error again.
- `main` can't raise: handle every error there.

`except` also ends a one-line binding. On a call that can raise, it handles
**every** error of the expression, which is the way to turn one error into
another:

```ouro
record ReadError:
    key: str

record ConfigError:
    message: str

def load(key: str) -> int | None raises ReadError:
    if key == "":
        raise ReadError(key=key)
    if key == "missing":
        return None
    return len(key)

def need(key: str) -> int raises ConfigError:
    n = load(key) except e:
        raise ConfigError(message=f"could not read '{e.key}'")
    value = n except:
        raise ConfigError(message=f"{key} is missing")
    return value

def main() -> None:
    try:
        print(need("abc"))
        print(need("missing"))
    except ConfigError(message=m):
        print(m)
    try:
        print(need(""))
    except ConfigError(message=m):
        print(m)
```

```output
3
missing is missing
could not read ''
```

Errors take precedence: `load` returns `int | None` and can also raise, so the
first `except` handles the error and the value stays optional. A second
`except:` unwraps the `None`. The block of a one-line `except` must leave the
function, with a `return` or a `raise`.

A call that can raise, and returns something other than `None`, can't be a
bare statement: write `_ = f()` to discard the value.

An error type can be generic. `Problem[int]` and `Problem[str]` are different
error types, and `except` names the one it wants. A bare `except Problem:`
catches every instantiation.

```ouro
record Problem[T]:
    value: T

def first(n: int, tag: str) -> int raises Problem[int] | Problem[str]:
    if n == 0:
        raise Problem(value=tag)
    if n < 0:
        raise Problem(value=n)
    return n

def describe(n: int) -> str:
    try:
        return f"ok {first(n, 'zero')}"
    except Problem[int](value=v):
        return f"int problem {v}"
    except Problem[str] as p:
        return f"str problem {p.value}"

def main() -> None:
    print(describe(1))
    print(describe(0))
    print(describe(-4))
```

```output
ok 1
str problem zero
int problem -4
```

Generic code can raise a generic error type built from its own type
parameters. Each call fills them in: `check` called with a `Bad` raises
`RuleFailed[Bad]`.

```ouro
record RuleFailed[E]:
    rule: str
    error: E

record Bad:
    code: int

def check[E](rule: str, err: E, ok: bool) -> int raises RuleFailed[E]:
    if not ok:
        raise RuleFailed(rule=rule, error=err)
    return 1

def main() -> None:
    try:
        print(check("positive", Bad(code=1), True))
        print(check("small", Bad(code=2), False))
    except RuleFailed[Bad] as f:
        print(f"{f.rule} failed with code {f.error.code}")
```

```output
1
small failed with code 2
```

### Lending and `with`

Some values need cleanup after use. A function marked `lends` gives its
value to a caller for a while, then runs its own cleanup. It does setup, then
`yield value` exactly once, then cleanup. `yield` hands back an `Outcome`
(`Ok` or `Failed`) that says how the borrower's block ended.

The caller uses `with f(x) as name:`. The block runs while the value is lent,
and the cleanup runs however the block ends: normally, by `return`, or by
an error.

```ouro
def resource(name: str) -> str lends:
    print("open " + name)
    outcome = yield name
    print("close " + name)

def early(n: int) -> int:
    with resource("a") as r:
        print("using " + r)
        if n > 0:
            return n * 2
    return 0

def main() -> None:
    print(early(3))
    print(early(0))
```

```output
open a
using a
close a
6
open a
using a
close a
0
```

- Calling a lending function without `with` is an error.
- Setup errors (before the `yield`) skip the cleanup, because nothing was lent.
- Cleanup can't raise.

### Generics

Generics use Python 3.12 syntax. A bound such as `T: Eq` says what the body
needs to do with a `T`.

```ouro
enum Pair[A, B]:
    Both(left: A, right: B)

def swap[A, B](p: Pair[A, B]) -> Pair[B, A]:
    match p:
        case Both(l, r):
            return Pair.Both(r, l)

def count[T: Eq](xs: list[T], x: T) -> int:
    return len([y for y in xs if y == x])

def main() -> None:
    match swap(Pair.Both(1, "one")):
        case Both(s, n):
            print(f"{s} {n}")
    print(count(["a", "b", "a"], "a"))
```

```output
one 1
2
```

The compiler keeps distinct types distinct: `count([1, 2], "a")` is an error.

`T: Ord` lets the body compare with `<`, `<=`, `>` and `>=`. It accepts `int`,
`float`, `str`, `Date` and `DateTime`, and it doesn't allow `==`.

```ouro
def larger[T: Ord](a: T, b: T) -> T:
    if a > b:
        return a
    return b

def main() -> None:
    print(larger(3, 7))
    print(larger("pear", "apple"))
```

```output
7
pear
```

### Type aliases and distinct types

`type X = ...` is a transparent alias. `record X(Base)` is a record that wraps
exactly one value: a **different** type with the same representation as
`Base`, so an order id can never be passed where an invoice id (or a plain
`str`) is expected. You construct one with the type name and unwrap it with
`.value`. It gets `==`, ordering and hashing from its base, with no
`implements Eq` needed. It can't declare fields, but a body can hold methods
and properties, as in any record:

```ouro
type Count = int

record InvoiceId(str)
record OrderId(str)

record Cents(int):
    def dollars(self) -> int:
        return self.value // 100

def describe(id: InvoiceId, total: Cents, lines: Count) -> str:
    return f"invoice {id.value}: {total.dollars()} dollars, {lines} lines"

def main() -> None:
    inv = InvoiceId("inv-1")
    order = OrderId("ord-9")
    print(describe(inv, Cents(1250), 3))
    print(order.value, Cents(5) < Cents(7))
```

```output
invoice inv-1: 12 dollars, 3 lines
ord-9 True
```

`describe(order, Cents(1250), 3)` is a compile error. A record that wraps a
value can't be printed directly, because conversion is always explicit: print
`id.value`.

### Modules, imports and `private`

A file is a module, and a directory is a package. There are no `__init__`
files. Imports are `from x import a, b` and `import x` (then `x.a`), with
dots for packages, and parentheses for a long list. There is no `import *`, and
import cycles are errors. Importing a module has no side effects.

Names are public by default. `private` hides a function or a record field
outside its own file, so another file can't construct, `replace` or match on a
private field. That is how a module keeps an invariant.

```text
# shapes.ouro
record Square:
    private side: int

def make(side: int) -> Square | None:
    if side <= 0:
        return None
    return Square(side=side)

def area(s: Square) -> int:
    return s.side * s.side

# main.ouro
from shapes import make, area

def main() -> None:
    sq = make(4) except:
        return
    print(area(sq))        # 16; Square(side=4) here would be an error
```

(Blocks marked `text` are illustrations that span several files, so the test
suite doesn't run them. `examples/orders` and `examples/payroll` are full
multi-file programs.)

### Checks

The shipped `checks` module has rules that return, or raise `Invalid` with a
`message`: `length(s, min_len, max_len)`, `matches(s, pattern)`,
`between(x, low, high)` and `max_items(xs, n)`. `matches` must match the whole
string. An invalid pattern stops the program.

```ouro
from checks import Invalid, length, matches, between

def check_handle(s: str) -> None raises Invalid:
    length(s, 3, 8)
    matches(s, "[a-z0-9_]+")

def main() -> None:
    try:
        check_handle("phil_1")
        check_handle("Phil!")
    except Invalid as e:
        print(e.message)
    try:
        between(70000, 1, 65535)
    except Invalid as e:
        print(e.message)
```

```output
must match [a-z0-9_]+
must be between 1 and 65535
```

A record can carry a rule. `implements Checked` needs a
`def check(self) -> None raises Invalid`, and every constructor call and
`replace` of that record runs it, so the call can raise `Invalid`. When every
argument is a constant (a literal, `None` or a negated number), the compiler
runs `check` itself while compiling. Such a build can't raise, so it works
anywhere, including at top level, and a failing one is a compile error.

```ouro
from checks import Checked, Invalid, length, matches

record Handle(str) implements Checked:
    def check(self) -> None raises Invalid:
        length(self.value, 3, 20)
        matches(self.value, "[a-z0-9_]+")

def show(s: str) -> None:
    try:
        h = Handle(s)
        print(f"ok {h.value}")
    except Invalid as e:
        print(f"{s}: {e.message}")

def main() -> None:
    show("phil_1")
    show("Phil!")
```

```output
ok phil_1
Phil!: must match [a-z0-9_]+
```

A constant build is checked while compiling and doesn't raise:

```ouro
from checks import Checked, Invalid, length, matches

record Handle(str) implements Checked:
    def check(self) -> None raises Invalid:
        length(self.value, 3, 20)
        matches(self.value, "[a-z0-9_]+")

admin = Handle("root")

def main() -> None:
    print(admin.value)
```

```output
root
```

Change `"root"` to `"Root!"` and the program doesn't compile:

```text
error: `Handle("Root!")` fails its check: must match [a-z0-9_]+
  --> main.ouro:8:9
   |
 8 | admin = Handle("Root!")
   |         ^^^^^^^^^^^^^^^
   |
   = note: `check` ran while compiling, because every argument is a constant
```

### JSON

`implements Json` derives `encode` and a strict `decode` for a record or enum. `Json`, `ValidationError` and `Problem` come from the built-in `json` module.

```ouro
from json import Json, ValidationError

record User implements Json:
    name: str
    tags: list[str]
    nick: str | None = None


def main() -> None:
    u = User(name="Ada", tags=["a", "b"])
    print(u.encode())
    try:
        back = User.decode('{"name": "Bo", "tags": [], "nick": null}')
        print(back.name)
    except ValidationError as e:
        print(e.status)
```

```output
{"name": "Ada", "tags": ["a", "b"], "nick": null}
Bo
```

`v.encode()` returns a `str`: fields in declaration order, `None` as `null`. `X.decode(text)` raises `ValidationError`, so it needs a `try` or `raises` like any raising call.

Decoding is strict: nothing is coerced, unknown fields are problems, and `null` is only accepted where the type has `| None`. Every problem is collected, with its path, into one `ValidationError`. It has `problems` (each with `path` and `message`) and `status`, which is 422.

```ouro
from json import Json, ValidationError
from checks import Checked, Invalid, length


record Handle(str) implements Checked:
    def check(self) -> None raises Invalid:
        length(self.value, 3, 8)


record Author implements Json:
    handle: Handle


record Post implements Json:
    title: str
    author: Author
    tags: list[str]
    views: int


def main() -> None:
    text = '{"title": 7, "author": {"handle": "ab"}, "tags": ["x", 2], "extra": true}'
    try:
        p = Post.decode(text)
        print(p.title)
    except ValidationError as e:
        print(e.status)
        _ = [print(f"{p.path}: {p.message}") for p in e.problems]
```

```output
422
extra: unknown field
title: expected a string, got a number
author.handle: must be 3 to 8 characters
tags[1]: expected a string, got a number
views: missing
```

A single-value record such as `Handle` goes on the wire as its base value, and doesn't need to say `implements Json` when its base is `Json`. Decoding runs its `check`, and a failure becomes a problem at that path. Text that isn't JSON is one problem at path `""`, such as `isn't JSON: ... at line 1, column 5`.

An enum that implements `Json` encodes a plain case as its name and a payload case as an object with a `"type"` field:

```ouro
from json import Json, ValidationError

enum Event implements Json:
    Joined(name: str, age: int)
    Left


def main() -> None:
    print(Event.Joined(name="z", age=3).encode())
    try:
        e = Event.decode('{"type": "Nope"}')
        print(e.encode())
    except ValidationError as err:
        _ = [print(f"{p.path}: {p.message}") for p in err.problems]
```

```output
{"type": "Joined", "name": "z", "age": 3}
type: unknown case "Nope"
```

Every field of a `Json` type must itself be `Json`:

```text
error: `NewUser` can't implement `Json`
  --> main.ouro:8:5
   |
 8 |     author: User
   |     ^^^^^^ field `author` has type `User`, which isn't `Json`
```

A generic record is `Json` per concrete type, and `decode` takes its type from the annotation, as in `p: Page[User] = Page.decode(text) except e: ...`. A `record` has one contract, so it can't implement both `Json` and `Checked` yet; put the rules on wraps, as above.

#### Wire names

Fields go on the wire as written. Pass `names=Names.Camel` to `encode` or `decode` to use camelCase keys. Paths in a `ValidationError` use the wire names too:

```ouro
from json import Json, ValidationError, Names


record Post implements Json:
    like_count: int
    author_name: str


def main() -> None:
    post = Post(like_count=3, author_name="ann")
    print(post.encode())
    print(post.encode(names=Names.Camel))
    try:
        p = Post.decode('{"likeCount": 3}', names=Names.Camel)
        print(p.like_count)
    except ValidationError as e:
        _ = [print(f"{p.path}: {p.message}") for p in e.problems]
```

```output
{"like_count": 3, "author_name": "ann"}
{"likeCount": 3, "authorName": "ann"}
authorName: missing
```

`names` is keyword-only and takes any `Names` value, so a function can pass one on. Leaving it out means `Names.AsWritten`. Only record and payload-case field names change: plain case names and the `"type"` key stay as written. Two fields that get the same wire name are a compile error, even if nothing encodes the type with `Names.Camel`:

```text
error: fields `user_id` and `userId` both go on the wire as `userId` with `Names.Camel`
  --> main.ouro:6:5
   |
 6 |     userId: int
   |     ^^^^^^
   |
 5 |     user_id: int
   |     ------- `user_id` is declared here
```

### Web forms

The `web` library adds four declarations that turn functions into JSON endpoints: `group`, `detail`, `listing` and `action`. `handle(router, request)` runs a request through them and returns a `Response` with a `status` and a `body`. There is no server yet, so `handle` is how you reach an endpoint, in tests or from your own code.

```ouro
from json import Json
from legacy_web import Request, Router, group, detail, listing, action, handle


record Note:
    id: int
    title: str
    pinned: bool


record NoteOut implements Json:
    id: int
    title: str


record NewNote implements Json:
    title: str


record NotFound implements Json:
    what: str
    status: int = 404


record Locked implements Json:
    reason: str
    status: int = 409


def make(id: int) -> Note:
    return Note(id=id, title=f"note {id}", pinned=id == 2)


def get_note(id: int) -> Note raises NotFound:
    if id > 3:
        raise NotFound(what=f"note {id}")
    return make(id)


def out(note: Note) -> NoteOut:
    return NoteOut(id=note.id, title=note.title)


group notes(path="/notes", load=get_note)


detail notes(note) -> NoteOut:
    return out(note)


listing notes() -> list[NoteOut]:
    return [out(make(i)) for i in range(1, 4)]


action notes.create(input: NewNote) -> NoteOut:
    return NoteOut(id=4, title=input.title)


action notes.pin(note, available=not note.pinned, disabled="locked" if note.id == 3 else None) -> None | Locked:
    print(f"pinned {note.id}")
    return None


def show(router: Router, method: str, path: str, body: str) -> None:
    r = handle(router, Request(method=method, path=path, body=body))
    print(f"{r.status} {r.body}")


def main() -> None:
    router = Router(groups=[notes])
    show(router, "GET", "/notes/1", "")
    show(router, "GET", "/notes/9", "")
    show(router, "POST", "/notes/query", '{"limit": 2}')
    show(router, "POST", "/notes/actions/create", '{"title": "new"}')
    show(router, "POST", "/notes/1/actions/pin", "")
    show(router, "POST", "/notes/2/actions/pin", "")
    show(router, "POST", "/notes/3/actions/pin", "")
```

```output
200 {"id": 1, "title": "note 1"}
404 {"what": "note 9", "status": 404}
200 {"items": [{"id": 1, "title": "note 1"}, {"id": 2, "title": "note 2"}], "total": 3, "limit": 2, "offset": 0, "has_more": true}
200 {"id": 4, "title": "new"}
pinned 1
204 
403 {"status": 403}
409 {"reason": "locked", "status": 409}
```

- A `group` names a path and a `load` function. `load` takes one id (an `int`, a `str`, or a record wrapping one) and may raise errors. An id that doesn't decode is a 422.
- A `detail` is `GET <path>/<id>` and gets the loaded object. A `listing` is `POST <path>/query`; its body returns a `list`, and the form pages it: `limit` (1 to 200, default 25) and `offset`, with `total` and `has_more` in the reply.
- An `action` is `POST <path>/<id>/actions/<name>`, or `<path>/actions/<name>` when it takes only an input record. One input record decodes from the request body.
- The `available` setting makes the action a 403 when false. `disabled` takes a reason string, or `None` when the action is allowed, and gives a 409 carrying the reason when it is a string. Both can read the loaded object.
- Errors go in `raises` or in a `| Error` return type. Either way the error's `status` field (default 400) becomes the response status. A body that doesn't decode is a 422 `ValidationError`, and a route that doesn't match is a 404.

#### Dependencies

A `dependency` (from `deps`) is a form that makes a value for the endpoints that ask for it. Its parameters are its own dependencies, and its return type is what it provides. A form parameter whose type implements `Json` is decoded from the request; any other typed parameter is a dependency, matched by type. Dependencies are listed with `dependencies=[...]` on `Router(...)`, a `group` or a single form, and the closest list wins.

A dependency that needs cleanup lends its value (`-> T lends`). The code after `yield` runs when the request ends, in reverse order of creation, and receives an `Outcome`: `Failed` if something raised, `Ok` otherwise (a returned error record is `Ok`). Dependencies are created only after the request has decoded, so a 404 or 422 creates nothing.

```ouro
from legacy_deps import dependency
from json import Json
from legacy_web import Request, Router, group, action, handle


record Outer:
    n: int


record Inner:
    n: int


record Broken implements Json:
    status: int = 500


def label(outcome: Outcome) -> str:
    match outcome:
        case Ok:
            return "ok"
        case Failed:
            return "failed"


dependency outer() -> Outer lends:
    print("open outer")
    outcome = yield Outer(n=1)
    print("close outer " + label(outcome))


dependency inner(o: Outer) -> Inner lends:
    print("open inner")
    outcome = yield Inner(n=o.n + 1)
    print("close inner " + label(outcome))


group jobs(path="/jobs", dependencies=[outer, inner])


action jobs.run(i: Inner) -> None:
    print(f"run {i.n}")


action jobs.crash(i: Inner) -> None raises Broken:
    raise Broken()


def show(router: Router, path: str) -> None:
    r = handle(router, Request(method="POST", path=path, body=""))
    print(f"{path} -> {r.status}")


def main() -> None:
    router = Router(groups=[jobs])
    show(router, "/jobs/actions/run")
    show(router, "/jobs/actions/crash")
```

```output
open outer
open inner
run 2
close inner ok
close outer ok
/jobs/actions/run -> 204
open outer
open inner
close inner failed
close outer failed
/jobs/actions/crash -> 500
```

`scope=Scope.App` makes a dependency that is created on the first request that needs it and kept for the life of the process. For now an app-scoped dependency can't lend and can't need a request-scoped one. A missing dependency, a duplicate in one list and a loop are compile errors.

#### Sessions in forms

A form parameter typed `Session` isn't decoded from the body; it is a dependency, which the Router lists: `Router(..., dependencies=[db_url, legacy_orm.database, legacy_orm.session])`, where `db_url` is an app-scoped `dependency` that returns the `DatabaseUrl`. A request that uses a session runs in one transaction: it commits when the request succeeds (a returned error record counts) and rolls back when something raises. A group's `load` takes its dependencies first, then the id.

```ouro
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, connect, create_tables, model
from legacy_web import Request, Router, group, detail, action, handle


model Note(table="notes"):
    id: NoteId
    text: str


record NoteOut implements Json:
    id: int
    text: str


record NewNote implements Json:
    text: str


record Missing implements Json:
    status: int = 404


def get_note(session: Session, id: NoteId) -> Note raises Missing:
    found = session.query(Note).where(Note.id == id).first()
    if found is None:
        raise Missing()
    return found


group notes(path="/notes", load=get_note)


detail notes(note) -> NoteOut:
    return NoteOut(id=note.id.value, text=note.text)


action notes.create(session: Session, input: NewNote) -> NoteOut:
    made = session.add(Note, text=input.text)
    return NoteOut(id=made.id.value, text=made.text)


action notes.fail(note, session: Session) -> None raises Missing:
    _ = session.update(note, text="changed")
    raise Missing()


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(":memory:")


def show(router: Router, method: str, path: str, body: str) -> None:
    r = handle(router, Request(method=method, path=path, body=body))
    print(f"{r.status} {r.body}")


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    router = Router(groups=[notes], dependencies=[db_url, legacy_orm.database, legacy_orm.session])
    show(router, "POST", "/notes/actions/create", '{"text": "hi"}')
    show(router, "POST", "/notes/1/actions/fail", "")
    show(router, "GET", "/notes/1", "")
```

```output
200 {"id": 1, "text": "hi"}
404 {"status": 404}
200 {"id": 1, "text": "hi"}
```

The failed action's write was rolled back, so the note keeps its text. What `load` loads also counts for the not-loaded check of each detail and action.

#### Listings over a query

A listing body may return a query instead of a list. Write `session.query(Post).map(to_out)`: the form counts the rows in SQL, pages the query with `LIMIT` and `OFFSET`, and applies `to_out` to each row of the page. `sort=` names the columns of the model that set the default order and that a request may sort by. The request's `sorts` come first, then `sort=`, then the query's own `order_by`, then the id. Nulls sort last. A column in `sort=` is checked against the model when the program compiles. `sort=` on a listing that returns a plain list is an error.

```ouro
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, connect, create_tables, model, transaction
from legacy_web import Request, Router, group, listing, handle


model Post(table="posts"):
    id: PostId
    title: str
    rank: int | None


record PostOut implements Json:
    id: int
    title: str


def to_out(p: Post) -> PostOut:
    return PostOut(id=p.id.value, title=p.title)


group posts(path="/posts")


listing posts(session: Session, sort=[Post.title]) -> list[PostOut]:
    return session.query(Post).map(to_out)


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(":memory:")


def show(router: Router, body: str) -> None:
    r = handle(router, Request(method="POST", path="/posts/query", body=body))
    print(f"{r.status} {r.body}")


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        _ = session.add(Post, title="b", rank=None)
        _ = session.add(Post, title="a", rank=2)
        _ = session.add(Post, title="c", rank=1)
    router = Router(groups=[posts], dependencies=[db_url, legacy_orm.database, legacy_orm.session])
    show(router, '{"limit": 2}')
    show(router, '{"sorts": [{"column": "title", "direction": "desc"}], "limit": 1}')
    show(router, '{"sorts": [{"column": "rank"}]}')
```

```output
200 {"items": [{"id": 2, "title": "a"}, {"id": 1, "title": "b"}], "total": 3, "limit": 2, "offset": 0, "has_more": true}
200 {"items": [{"id": 3, "title": "c"}], "total": 3, "limit": 1, "offset": 0, "has_more": true}
422 {"problems": [{"path": "sorts[0].column", "message": "unknown column \"rank\", expected one of title"}], "status": 422}
```

A request can only sort by a column listed in `sort=`, and a bad one is a 422 that lists the allowed columns.

#### Searching a listing

`search=` lists string columns (`str` or `str | None`), of the model or through a relationship. A request's `search` text keeps the rows where any of those columns contains it, ignoring case, and puts the rows that match more columns first. `total` counts only the matches. The text is trimmed, and `null` or an empty string means no search. `%` and `_` are ordinary characters. The request's `sorts` and `sort=` then break ties. A `search` sent to a listing with no `search=` columns is a 422.

```ouro
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, connect, create_tables, model, transaction
from legacy_web import Request, Router, group, listing, handle


model Post(table="posts"):
    id: PostId
    title: str
    body: str | None


record PostOut implements Json:
    id: int
    title: str


def to_out(p: Post) -> PostOut:
    return PostOut(id=p.id.value, title=p.title)


group posts(path="/posts")


listing posts(session: Session, search=[Post.title, Post.body]) -> list[PostOut]:
    return session.query(Post).map(to_out)


listing posts.plain(session: Session) -> list[PostOut]:
    return session.query(Post).map(to_out)


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(":memory:")


def show(router: Router, path: str, body: str) -> None:
    r = handle(router, Request(method="POST", path=path, body=body))
    print(f"{r.status} {r.body}")


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        _ = session.add(Post, title="Hello world", body=None)
        _ = session.add(Post, title="other", body="none")
        _ = session.add(Post, title="say hello", body="HELLO")
    router = Router(groups=[posts], dependencies=[db_url, legacy_orm.database, legacy_orm.session])
    show(router, "/posts/query", '{"search": "hello"}')
    show(router, "/posts/query", '{"search": ""}')
    show(router, "/posts/plain/query", '{"search": "hello"}')
```

```output
200 {"items": [{"id": 3, "title": "say hello"}, {"id": 1, "title": "Hello world"}], "total": 2, "limit": 25, "offset": 0, "has_more": false}
200 {"items": [{"id": 1, "title": "Hello world"}, {"id": 2, "title": "other"}, {"id": 3, "title": "say hello"}], "total": 3, "limit": 25, "offset": 0, "has_more": false}
422 {"problems": [{"path": "search", "message": "this listing has no search columns"}], "status": 422}
```

#### Filtering a listing

`filters=` lists the columns a request may filter on, of the model or through a relationship. The column's type decides the filter: `text` for `str`, `range` for `int` and `float`, `date` for `Date` and `DateTime` (whole UTC days), `boolean` for `bool`, and `enum` for enums and ids. A `T | None` column also takes a `null` filter. A request's `filters` are all applied (AND), before search and paging, so `total` counts only the matches. Every bad filter is reported in one 422 that says what would have been accepted.

```ouro
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, connect, create_tables, model, transaction
from legacy_web import Request, Router, group, listing, handle


model Post(table="posts"):
    id: PostId
    title: str
    rank: int
    note: str | None


record PostOut implements Json:
    id: int
    title: str


def to_out(p: Post) -> PostOut:
    return PostOut(id=p.id.value, title=p.title)


group posts(path="/posts")


listing posts(
    session: Session,
    filters=[Post.title, Post.rank, Post.note],
) -> list[PostOut]:
    return session.query(Post).map(to_out)


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(":memory:")


def show(router: Router, body: str) -> None:
    r = handle(router, Request(method="POST", path="/posts/query", body=body))
    print(f"{r.status} {r.body}")


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        _ = session.add(Post, title="Alpha", rank=1, note=None)
        _ = session.add(Post, title="beta", rank=2, note="x")
        _ = session.add(Post, title="Gamma", rank=3, note="y")
    router = Router(groups=[posts], dependencies=[db_url, legacy_orm.database, legacy_orm.session])
    show(router, '{"filters": [{"type": "range", "column": "rank", "start": 2}]}')
    show(router, '{"filters": [{"type": "null", "column": "note", "is_null": true}]}')
    show(router, '{"filters": [{"type": "range", "column": "title", "start": 2}]}')
```

```output
200 {"items": [{"id": 2, "title": "beta"}, {"id": 3, "title": "Gamma"}], "total": 2, "limit": 25, "offset": 0, "has_more": false}
200 {"items": [{"id": 1, "title": "Alpha"}], "total": 1, "limit": 25, "offset": 0, "has_more": false}
422 {"problems": [{"path": "filters[0].type", "message": "column \"title\" does not accept a \"range\" filter, expected one of text, enum"}], "status": 422}
```

#### Guards and headers

A guard is an ordinary function that returns `None` and raises to refuse the
request. List it in `guards=` on the `Router`, a `group` or a member. Guards add
up from the outside in: the `Router`'s run first, then the group's, then the
member's, each in list order. They run after the request is decoded and before
`load`, `available=`, `disabled=` and the body. A guard listed at more than one
layer runs once, at the outermost.

```ouro
# Guards add up: the Router's run first, then the group's, then the member's.
from json import Json
from legacy_web import Request, Router, group, action, handle


record Out implements Json:
    ok: bool


def at_router() -> None:
    print("guard: router")


def at_group() -> None:
    print("guard: group")


def at_member() -> None:
    print("guard: member")


group things(path="/things", guards=[at_group])


action things.make(guards=[at_member]) -> Out:
    print("body")
    return Out(ok=True)


action things.plain() -> Out:
    print("body")
    return Out(ok=True)


def show(router: Router, path: str) -> None:
    r = handle(router, Request(method="POST", path=path))
    print(f"{r.status} {r.body}")


def main() -> None:
    router = Router(groups=[things], guards=[at_router])
    show(router, "/things/actions/make")
    show(router, "/things/actions/plain")
```

```output
guard: router
guard: group
guard: member
body
200 {"ok": true}
guard: router
guard: group
body
200 {"ok": true}
```

A guard's parameters are injected like a handler's, so a guard can ask for a
dependency. `Request` is itself a built-in dependency: it has `headers`, and
`request.header(name)` returns the first value of a header (the name ignores
case) or `None`. `request.bearer()` returns the token of an
`Authorization: Bearer ...` header, or `None`. What a guard raises must
implement `Json` and have a `status`.

```ouro
# The sign-in shape: a dependency reads the bearer token, a guard asks for it.
from legacy_deps import dependency
from json import Json
from legacy_web import Request, Router, group, action, handle


record Me:
    name: str


record Unauthorized implements Json:
    why: str
    status: int = 401


record Hello implements Json:
    name: str


dependency me(request: Request) -> Me raises Unauthorized:
    token = request.bearer()
    if token is None:
        raise Unauthorized(why="no token")
    if token != "secret":
        raise Unauthorized(why="bad token")
    return Me(name="ann")


def signed_in(who: Me) -> None:
    return None


group account(path="/account")


action account.hello(who: Me) -> Hello:
    return Hello(name=who.name)


def call(router: Router, headers: list[tuple[str, str]]) -> None:
    r = handle(
        router,
        Request(method="POST", path="/account/actions/hello", headers=headers),
    )
    print(f"{r.status} {r.body}")


def main() -> None:
    router = Router(groups=[account], dependencies=[me], guards=[signed_in])
    call(router, [])
    call(router, [("Authorization", "Bearer nope")])
    call(router, [("authorization", "bearer secret")])
```

```output
401 {"why": "no token", "status": 401}
401 {"why": "bad token", "status": 401}
200 {"name": "ann"}
```

The compiler works out each member's error list (decode errors, what its guards,
dependencies, `load` and handler raise, and the 403 and 409 of `available=` and
`disabled=`). The language server shows it when you hover the member.

#### Serving

`serve(router, port=)` runs the app as an HTTP/1.1 server on `127.0.0.1`
(`port=0` picks a free port and prints it). It creates the app-scoped
dependencies, including ones that `lend`, once before it accepts a request, then
answers one request at a time through `handle`. On Ctrl-C it finishes the
current request and cleans up in reverse with `Outcome.Ok`. A port that can't be
bound is a runtime trap. See `docs/serve.md`.

```text
dependency pool(scope=Scope.App) -> Pool lends:
    print("setup pool")
    outcome = yield Pool(n=4)
    print("cleanup pool")

APP = Router(groups=[things], dependencies=[pool])

def main() -> None:
    serve(APP, port=8080)
```

### `Date`

`Date` is a built-in calendar date. `Date.of(year, month, day)` returns
`Date | None`, because `2026-02-30` isn't a date. Dates have `.year`, `.month`,
`.day` and `.weekday` (Monday is 0, Sunday is 6, as in Python's
`date.weekday()`), compare with `==`, `<` and the rest, and print as `2026-02-14`.

```ouro
def main() -> None:
    feb_14 = Date.of(2026, 2, 14) except:
        return
    mar_1 = Date.of(2026, 3, 1) except:
        return
    print(feb_14)
    print(feb_14 < mar_1)
    print(mar_1.month)
    print(Date.of(2026, 2, 30))
```

```output
2026-02-14
True
3
None
```

`.weekday` is a field, not a call: write `d.weekday`, not `d.weekday()`.

```ouro
def main() -> None:
    d = Date.of(2026, 3, 2) except:
        return
    print(d.weekday)
    print(d.weekday < 5)
```

```output
0
True
```

### `DateTime`

`DateTime` is a built-in moment in time that always carries a fixed UTC
offset. `DateTime.of(year, month, day, hour, minute, second, offset_minutes)`
returns `DateTime | None`: the offset is required, and the result is `None`
when the time doesn't exist or the offset isn't within 24 hours. `==` and `<`
compare the moment, so the same instant at different offsets is equal. A
`DateTime` prints as ISO 8601, with `Z` for UTC and `+HH:MM` or `-HH:MM`
otherwise.

```ouro
def main() -> None:
    utc = DateTime.of(2026, 2, 14, 9, 30, 0, 0) except:
        return
    paris = DateTime.of(2026, 2, 14, 10, 30, 0, 60) except:
        return
    print(utc)
    print(paris)
    print(utc == paris)
    print(utc < paris)
    print(DateTime.of(2026, 2, 14, 24, 0, 0, 0))
```

```output
2026-02-14T09:30:00Z
2026-02-14T10:30:00+01:00
True
False
None
```

### Contracts and catalogs

This is what Ouro is for. A platform author declares an extension point as a
`contract`: required hooks have no body, hooks with a body are defaults an
implementation may override (using `Self` to call the implementation's other
hooks), and `id: str` is a required constant. Domain authors write stateless
implementations with `module ... implements`.

An implementation is a value, so a **catalog** is nothing more than a list of
them that the app builds explicitly. Importing a module never registers
anything.

```ouro
contract Greeter:
    id: str
    def greet(name: str) -> str
    def shout(name: str) -> str:
        return Self.greet(name) + "!"

module Hello implements Greeter:
    id = "hello"

    def greet(name: str) -> str:
        return "hello " + name

module Hi implements Greeter:
    id = "hi"

    def greet(name: str) -> str:
        return "hi " + name

    def shout(name: str) -> str:
        return "HI " + name

def main() -> None:
    catalog: list[Greeter] = [Hello, Hi]
    print(join([f"{g.id}: {g.shout('ann')}" for g in catalog], "\n"))
    print(Hello.greet("bo"))
```

```output
hello: hello ann!
hi: HI ann
hello bo
```

A contract's hooks can have an error type of their own: a type parameter that
appears in `raises`. Each implementation says what it is (`None` means the
hook raises nothing), and generic code names it like any type parameter, so
an engine can pass an implementation's errors through without knowing them.

```ouro
record OrderError:
    reason: str

contract Rule[S, E]:
    id: str
    def check(source: S) -> bool raises E

module Positive implements Rule[int, OrderError]:
    id = "positive"

    def check(source: int) -> bool raises OrderError:
        if source == 13:
            raise OrderError(reason="unlucky")
        return source > 0

module Always implements Rule[int, None]:
    id = "always"

    def check(source: int) -> bool:
        return True

def count_passing[S, E](rule: Rule[S, E], xs: list[S]) -> int raises E:
    return len([x for x in xs if rule.check(x)])

def main() -> None:
    print(count_passing(Always, [1, 2, 3]))
    try:
        print(count_passing(Positive, [1, 2, 13]))
    except OrderError(reason=r):
        print(f"failed: {r}")
```

```output
3
failed: unlucky
```

`count_passing(Always, ...)` needs no `try`, because `Always`'s error type is
`None`: the call can't fail. Inside `count_passing`, `E` is opaque. It can be
passed up, caught (`except _`, or `except E as e:`) and raised again, but not
constructed or inspected.

Anything that must hold for every implementation (checking for duplicate
ids, say) is an ordinary function outside the contract, so no implementation
can override it. `examples/payroll` builds a catalog of deduction rules
this way, with a `build_catalog` that raises `DuplicateRuleId`.
`examples/ledger` uses the compiler's `posting` form, a contract with
generated descriptors, for a double-entry ledger.

### Models and sessions

The `orm` library stores records in SQLite. A `model` is an immutable record
with a table name. `id: UserId` declares the id type, so a `UserId` can't be
used where a `PostId` is expected. `session.add`, `session.update` and
`session.delete` write rows inside a transaction, and return new values
rather than changing the old one.

```ouro
from legacy_orm import connect, create_tables, transaction, model


model User(table="users"):
    id: UserId
    name: str
    bio: str = ""


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        ann = session.add(User, name="Ann")
        renamed = session.update(ann, name="Anna", bio="x")
        print(ann.id.value, ann.name, renamed.name, renamed.bio)
        session.delete(renamed)
```

```output
1 Ann Anna x
```

The transaction commits when the `with` block ends and rolls back if it
raises. A field typed as another model is a relationship, stored as an
`author_id` column and set by id; `post.author` can't be read until a query
loads it (see "Loading relationships"). Defaults may be any expression, such as `now()`.

```ouro
from legacy_orm import connect, create_tables, transaction, model


model Author(table="authors"):
    id: AuthorId
    name: str


model Post(table="posts"):
    id: PostId
    author: Author
    editor: Author | None = None
    title: str


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        ann = session.add(Author, name="Ann")
        post = session.add(Post, author_id=ann.id, title="First")
        print(post.author_id.value, post.title)
```

```output
1 First
```

Mistakes in a write are compile errors: a missing field, an unknown field,
`id=`, or a wrong type. Database errors (a foreign key violation, updating a
deleted row, a nested `transaction` on one `Database`) stop the program.

### ORM queries

`session.query(Post)` starts a query. Methods build it up (`where`,
`order_by`, `limit`, `offset`) and others run it (`all`, `first`, `count`,
`exists`). Every query is one SQL statement, written when the program compiles:
a condition such as `Post.likes >= 2` becomes SQL, and values from the program
are sent as `?` placeholders. Inside a query method, `Post.likes` is a column,
not a value. Anywhere else it is a compile error. Building a query changes
nothing, so a query can be kept and extended.

```ouro
from legacy_orm import connect, create_tables, transaction, model


model Post(table="posts"):
    id: PostId
    title: str
    likes: int = 0


def titles(posts: list[Post]) -> str:
    return join(posts.map(fn(p) => p.title), ",")


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        _ = session.add(Post, title="a", likes=3)
        _ = session.add(Post, title="b", likes=1)
        _ = session.add(Post, title="c", likes=2)
        _ = session.add(Post, title="d", likes=3)
        posts = session.query(Post)
        liked = posts.where(Post.likes >= 2)
        print(titles(liked.order_by(Post.title).all()))
        print(titles(liked.order_by(Post.likes.desc, Post.title).all()))
        print(titles(posts.order_by(Post.title).limit(2).offset(1).all()))
        print(liked.count(), liked.exists(), posts.where(Post.likes > 9).exists())
        top = posts.order_by(Post.likes.desc, Post.title).first()
        if top is not None:
            print(top.title)
```

```output
a,c,d
a,d,c
b,c
3 True False
a
```

`first` returns `Post | None`. `.desc` is only valid inside `order_by`, and a
later `order_by` replaces the earlier one. `limit` and `offset` take any `int`
(a negative one stops the program). `count` counts rows after `limit` and
`offset`.

Conditions combine with `and`, `or` and `not`. A part that uses no column is
ordinary Ouro, evaluated first. That makes an optional filter one line:
`x is None or ...` drops the clause when `x` is `None`.

```ouro
from legacy_orm import connect, create_tables, transaction, model, Session


model Post(table="posts"):
    id: PostId
    title: str
    likes: int = 0


def search(session: Session, word: str | None, min_likes: int | None) -> str:
    rows = (
        session
        .query(Post)
        .where(word is None or Post.title.contains(word))
        .where(min_likes is None or Post.likes >= min_likes)
        .order_by(Post.title)
        .all()
    )
    return join(rows.map(fn(p) => p.title), ",")


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        _ = session.add(Post, title="red car", likes=5)
        _ = session.add(Post, title="red bus", likes=1)
        _ = session.add(Post, title="blue car", likes=3)
        print(search(session, None, None))
        print(search(session, "car", None))
        print(search(session, "red", 2))
```

```output
blue car,red bus,red car
blue car,red car
red car
```

Columns work with the operators that SQL has: comparisons, `+ - *`, string `+`,
`.contains`, `.startswith`, `.endswith`, `.lower()`, `len(...)` and `in` with a
list. Comparing an optional column with a value follows Ouro's rules (a `NULL`
is not equal to a value), so `Post.editor_id == x` is written `IS ?` in SQL.

A column of a related model is reached through the relationship, and the query
joins the table for you. The join is a `LEFT JOIN` when any step is optional,
and a column reached that way is optional too. `select` returns one column
instead of whole rows, and `in` accepts a `select` as a subquery. Call `select`
last.

```ouro
from legacy_orm import connect, create_tables, transaction, model


model Author(table="authors"):
    id: AuthorId
    name: str


model Post(table="posts"):
    id: PostId
    author: Author
    editor: Author | None = None
    title: str


model Follow(table="follows"):
    id: FollowId
    follower: Author
    followee: Author


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        ann = session.add(Author, name="Ann")
        bo = session.add(Author, name="Bo")
        _ = session.add(Post, author_id=ann.id, title="p1", editor_id=bo.id)
        _ = session.add(Post, author_id=bo.id, title="p2")
        _ = session.add(Follow, follower_id=ann.id, followee_id=bo.id)
        by_ann = session.query(Post).where(Post.author.name == "Ann")
        print(by_ann.count())
        print(session.query(Post).where(Post.editor.name == "Bo").count())
        print(session.query(Post).where(Post.editor is None).count())
        names = session.query(Post).order_by(Post.id).select(Post.editor.name).all()
        print(len(names))
        followed = (
            session
            .query(Follow)
            .where(Follow.follower_id == ann.id)
            .select(Follow.followee_id)
        )
        print(session.query(Post).where(Post.author_id in followed).count())
```

```output
1
1
1
2
1
```

`update` and `delete` on a query change every matching row in one statement
and return how many rows changed. `update` takes field values, which may use
the model's own columns.

```ouro
from legacy_orm import connect, create_tables, transaction, model


model Post(table="posts"):
    id: PostId
    title: str
    likes: int = 0


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        _ = session.add(Post, title="a", likes=1)
        _ = session.add(Post, title="b", likes=2)
        _ = session.add(Post, title="c", likes=3)
        bumped = session.query(Post).where(Post.likes >= 2).update(
            likes=Post.likes + 1,
        )
        print(bumped)
        removed = session.query(Post).where(Post.title == "a").delete()
        print(removed, session.query(Post).count())
        best = session.query(Post).order_by(Post.likes.desc).first()
        if best is not None:
            print(best.title, best.likes)
```

```output
2
1 2
c 4
```

Mistakes are compile errors: an unknown column, a comparison between the wrong
types, a call that has no SQL form (`f(Post.title)`), a column outside a query
method, a model other than the query's own, `update` of `id`, or anything after
`select`. For example, this program is rejected:

```text
def f() -> None:
    print(Post.author.nope)
```

```text
error: `User` has no column `nope`
```

### Loading relationships

A relationship is read only when the query loads it. `.load(Post.author)` joins
the author's table and fills `post.author` with an `Author` (or `Author | None`
when the relationship is optional, using a `LEFT JOIN`). `.load` takes one or
more paths, and a path can go further: `.load(Post.author.team)`. Every step
must be a relationship, and `.load` goes before `select`.

```ouro
from legacy_orm import connect, create_tables, transaction, model


model Author(table="authors"):
    id: AuthorId
    name: str


model Post(table="posts"):
    id: PostId
    author: Author
    title: str


def label(post: Post) -> str:
    return f"{post.title} by {post.author.name}"


def main() -> None:
    db = connect(":memory:")
    create_tables(db)
    with transaction(db) as session:
        ann = session.add(Author, name="Ann")
        bo = session.add(Author, name="Bo")
        _ = session.add(Post, author_id=ann.id, title="p1")
        _ = session.add(Post, author_id=bo.id, title="p2")
        posts = session.query(Post).load(Post.author).order_by(Post.id).all()
        print(join(posts.map(label), ", "))
```

```output
p1 by Ann, p2 by Bo
```

Function signatures stay plain: `label` takes a `Post`. The compiler works out
that `label` reads `post.author`, and checks at every call that the value
passed in was loaded that way. It follows values through bindings, lists, list
methods, function calls and returns, across files. Forgetting `.load` is a
compile error that names the read and the query the rows came from:

```text
error: `post.author` isn't loaded
  help: add `.load(Post.author)` to that query
```

Rows from `session.add` and `session.update`, and values taken from record
fields, dicts and globals, have nothing loaded. The id is always there:
`post.author_id`.

## 3. What's different from Python

| In Python you write | In Ouro | Do this instead |
|---|---|---|
| `s.split(",")`, `s.strip()`, `", ".join(xs)` | `str` has only four methods (`contains`, `startswith`, `endswith`, `lower`); other scalar types have none; lists have only `map`, `filter`, `fold`, `sorted`, `any`, `all`, `find` | free functions: `split(s, ",")`, `strip(s)`, `join(xs, ", ")` |
| `len(x)`, `max(xs, key=f)` | `max`, `min` take a list (returns `T \| None`) or exactly two values (returns `T`); no `key=` | `max(xs)` or `max(a, b)`; to pick by a field, `xs.sorted(key=fn(p) => p.age)` and take the last |
| `"a" in s` (substring test) | `in` works on lists only | `s.contains("a")` |
| `d = {}`, `{1, 2}` | **no dict and no set** | a list of records or tuples; `x in xs` for membership |
| `for x in xs:` | **no `for` statement, no `while`** | a list comprehension to build a list, or a tail-recursive function with `match xs: case [first, *rest]:` |
| `x += 1`, `x = x + 1` | **no mutation**, no reassignment, no shadowing | pass the new value forward: `return go(n - 1, acc + 1)`; `replace(rec, f=v)` for records |
| `raise`, `try`/`except` | **typed errors**: a function lists what it can raise; no `finally`, no `else`, no catching what isn't declared | `def f() -> T raises E:`, `raise E(...)`, `try:`/`except E:`; or `T \| None` |
| `lambda x: x * 2`, `sorted(xs, key=f)`, `map(f, xs)` | lambdas are `fn(x) => x * 2`; sorting, mapping and filtering are **list methods** that chain | `xs.sorted(key=fn(s) => s.total)`, `xs.filter(fn(x) => x > 0).map(fn(x) => x * 2)`; see [Lambdas and list methods](#lambdas-and-list-methods) |
| `7 / 2` on ints | `/` is float-only, `//` is int-only | `7 // 2`, or `float(a) / float(b)` |
| `2**63` is a big number | `int` is 64-bit and **overflow traps** | `checked_add` and friends return `int \| None`; see [runtime failures](#5-runtime-failures) |
| `xs[i]`, `xs[-1]` | returns `T \| None`; negative indexes are `None` | `xs[i] except: ...`, or `match` / `is None` |
| `x = None` then maybe a value | optionals need `T \| None` and a check | `if x is None: return ...`; or `except:` |
| `if xs:` / `if s:` / `if n:` | **no truthiness**; conditions must be `bool` | `len(xs) > 0`, `s != ""`, `n != 0` |
| `a == b` on floats | rejected at compile time | compare with `<`/`>` and a tolerance |
| `int("12")` | `int` only converts a `float` | `parse_int("12")` returns `int \| None` |
| `print(xs)`, `print(record)` | print takes scalars and optionals only | `print(join([str(x) for x in xs], ", "))`; print a record's fields |
| `class C:` with methods, inheritance | `record`, `enum`, `contract`; no inheritance | a record with methods; a contract for an extension point |
| `x.y` on a record returns the field | same, but private fields are file-private | `private` hides names outside the file |
| `"a" "b"`, `"""..."""` | adjacent strings don't exist, and triple quotes exist only as docstrings on records and fields | `"a" + "b"`; `join([...], "\n")` for multi-line text |
| `sorted(xs)`, `any(...)`, `all(...)` | list methods: `xs.sorted()`, `xs.any(fn(x) => ...)` | `abs` isn't provided: `x if x >= 0 else -x` |
| `f"{x!r}"`, `f"{x=}"`, `f"{x:^10}"` | not supported | `f"x={x}"`; the supported specs are in [the reference](#format-specs) |
| `import x` runs code | importing has no effects | build catalogs and state explicitly in `main` |
| `def f(x):` without types | parameters and returns are **annotated** | `def f(x: int) -> int:` |
| the last expression is the value | **explicit `return`** on every path | `return expr` |

When you reach for one of these, `ouro check` tells you the Ouro way: for
example, `s.split(",")` says "`str` has the methods `contains`, `startswith`, `endswith` and `lower`;
for this, call the function `split(s, sep)`", `for` mentions recursion and comprehensions, and `{`
where an expression starts says Ouro has no dict or set literals.

## 4. Built-in reference

These names are in scope in every file. They can't be shadowed. Anything
not listed here isn't a built-in, except the [`math` module](#the-math-module)
at the end of this section, which you import first. (`Result`, `Ok` and `Err` don't exist: see
[Errors](#errors-raises-raise-tryexcept).)

All text functions treat a `str` as a sequence of Unicode code points, as in
Python.

### `print`

`print(x, ...) -> None`. Prints its arguments separated by one space, then a
newline. Each argument is an `int`, `float`, `bool`, `str` or an optional of
one of those (`None` prints as `None`). Lists, tuples, records (including
those that wrap one value) and enums aren't printable. A literal `None` isn't either. Takes no keyword
arguments.

### `int`

`int(x: float) -> int`. Truncates toward zero (`int(-2.7)` is `-2`). It is a
runtime failure if `x` is `nan` or outside the `int` range. It doesn't parse
text (use [`parse_int`](#parse_int)) and doesn't convert `bool`
(write `1 if b else 0`).

### `float`

`float(x: int) -> float`. Exact for values up to 2^53, rounded beyond that.

### `str`

`str(x) -> str`. Accepts exactly what an f-string placeholder accepts:
`int`, `float`, `bool`, `str` and optionals of those. `str(1.0)` is `"1.0"`.
`str(x)` of an optional holding `None` is `"None"`. Useful with `join` and
`{str(x):>6}` for types that take no format spec.

### `bool`

`bool` isn't a conversion function. `bool(x)` is an error that tells you
to compare explicitly (`n != 0`). `bool` is only a type name.

### `len`

`len(s: str) -> int` and `len(xs: list[T]) -> int`. The number of code points
or elements. Positional argument only.

### `range`

`range(stop: int) -> list[int]` and `range(start: int, stop: int) -> list[int]`.
The integers from `start` (default 0) up to but not including `stop`: a real
list, not a lazy range. `stop <= start` gives `[]`. There is no step: use
`[i * 2 for i in range(n)]`.

### `sum`

`sum(xs: list[int]) -> int` and `sum(xs: list[float]) -> float`. The empty
list gives `0` or `0.0`, so its element type must be known. A sum of `int`
traps on overflow.

### `max`

`max(xs: list[T]) -> T | None` for `list[int]`, `list[float]` and `list[str]`.
`None` for an empty list. No `key=`.

`max(a: T, b: T) -> T` takes two values of the same type (`int`, `float` or
`str`) and is never optional. It is `b if b > a else a`, so a tie gives `a`,
and a `nan` in either place leaves `a`: `max(nan, 1.0)` is `nan` and
`max(1.0, nan)` is `1.0`, as in Python. `int` and `float` don't mix:
`max(x, 0)` with `x: float` is an error, so write `max(x, 0.0)`. Three or more
values are an error (``` `max(...)` takes one list or two values ```); write a
list, `max([a, b, c])`, which is `int | None`.

```ouro
def main() -> None:
    print(max(3, 7))
    print(max("pear", "apple"))
    print(max([4, 9, 2]))
    nan = 1e308 * 10.0 - 1e308 * 10.0
    print(max(nan, 1.0))
    print(max(1.0, nan))
```

```output
7
pear
9
nan
1.0
```

### `min`

`min(xs: list[T]) -> T | None` and `min(a: T, b: T) -> T`, as `max`; the
two-value form is `b if b < a else a`. It is handy for a cap.

```ouro
def main() -> None:
    hours = 52
    print(min(hours, 40))
    print(min([4, 9, 2]))
    print(min(-0.5, 0.0))
```

```output
40
2
-0.5
```

### `join`

`join(parts: list[str], sep: str) -> str`. Concatenates `parts` with `sep`
between them. It doesn't convert items: `join([str(x) for x in xs], ", ")`.
The empty list gives `""`.

### `split`

`split(s: str, sep: str) -> list[str]`. Splits at every occurrence of `sep`.
Adjacent separators give empty strings (`split("a,,b", ",")` is
`["a", "", "b"]`), and `split("", ",")` is `[""]`. An empty `sep` is a compile
error: use `chars(s)`.

### `chars`

`chars(s: str) -> list[str]`. One string per code point. `chars("")` is `[]`.

### `strip`

`strip(s: str) -> str`. Removes leading and trailing whitespace.

### `parse_int`

`parse_int(s: str) -> int | None`. Accepts an optional sign (`+` or `-`) and
ASCII digits. Anything else gives `None`: spaces, an empty string, `"1.5"`, and
a number outside the `int` range.

### `checked_add`

`checked_add(a: int, b: int) -> int | None`. `a + b`, or `None` if it would
overflow.

### `checked_sub`

`checked_sub(a: int, b: int) -> int | None`. `a - b`, or `None` on overflow.

### `checked_mul`

`checked_mul(a: int, b: int) -> int | None`. `a * b`, or `None` on overflow.

### `checked_div`

`checked_div(a: int, b: int) -> int | None`. `a // b`, or `None` if `b` is `0`
or the result overflows (`-2^63 // -1`).

### `checked_mod`

`checked_mod(a: int, b: int) -> int | None`. `a % b` with floor semantics, or
`None` if `b` is `0`.

### `checked_pow`

`checked_pow(base: int, exp: int) -> int | None`. `base ** exp`, or `None` if
`exp < 0` or the result overflows. `checked_pow(x, 0)` is `1`.

### `replace`

`replace(record, field=value, ...) -> record`. A copy of a record with the named
fields changed, checked like a constructor: unknown fields and wrong types are
errors. It can't set a `private` field from outside the record's file.

### List methods

Lists have these methods; each returns a new value. `T` is the element type.

- `xs.map(f: fn(T) -> U) -> list[U]`
- `xs.filter(f: fn(T) -> bool) -> list[T]`
- `xs.fold(init: A, f: fn(A, T) -> A) -> A`
- `xs.sorted() -> list[T]`, for ordered `T` (`int`, `float`, `str`, `Date`, `DateTime`, and
  tuples of those)
- `xs.sorted(key=f: fn(T) -> K) -> list[T]`, a stable sort for ordered `K`
- `xs.any(f: fn(T) -> bool) -> bool` (`False` for an empty list)
- `xs.all(f: fn(T) -> bool) -> bool` (`True` for an empty list)
- `xs.find(f: fn(T) -> bool) -> T | None`, the first match

See [Lambdas and list methods](#lambdas-and-list-methods).

### `str` methods

`str` has four methods. Each returns a new value.

- `s.contains(x: str) -> bool`
- `s.startswith(x: str) -> bool`
- `s.endswith(x: str) -> bool`
- `s.lower() -> str`, with full Unicode lowercasing

An empty argument gives `True`. There are no keyword arguments. Other text
operations are free functions (`split`, `strip`, `join`, `chars`).

```ouro
def main() -> None:
    s = "Hello, World"
    print(s.contains("lo, W"))
    print(s.startswith("Hello"))
    print(s.endswith("x"))
    print(s.lower())
```

```output
True
True
False
hello, world
```

### `Date`

`Date` is a type. `Date.of(year: int, month: int, day: int) -> Date | None`
makes one, and is `None` when the date doesn't exist (month 13, February 30,
February 29 in a common year). A `Date` has `.year`, `.month`, `.day` and
`.weekday` (all `int`; Monday = 0 to Sunday = 6), supports `==` and `<` `<=` `>` `>=`, and prints as `2026-02-14`.

### `DateTime`

`DateTime` is a type: a moment in time with a UTC offset in minutes.
`DateTime.of(year: int, month: int, day: int, hour: int, minute: int, second: int, offset_minutes: int) -> DateTime | None`
makes one, and is `None` when the local time doesn't exist or the offset isn't
within ±24 hours. `==` and ordering compare the moment, and a `DateTime` prints
as ISO text, like `2026-02-14T09:30:00Z` or `2026-02-14T10:30:00+01:00`.

### `now`

`now() -> DateTime`. The current time in UTC, as a `DateTime` with offset 0. It takes no arguments.

### The `math` module

`math` is a built-in module. Its names are not in scope until you import
them, exactly as in Python, so a file that uses them still runs unchanged in
Python:

```ouro
from math import exp, log

def main() -> None:
    print(exp(0.0), log(1.0))
    print(log(0.0), log(-1.0), exp(1000.0))
```

```output
1.0 0.0
-inf nan inf
```

`import math` works too (then `math.exp(x)`). Using `exp` or `log` without an
import is an "unknown name" error that tells you which import to add.

- `exp(x: float) -> float`. `e ** x`.
- `log(x: float) -> float`. The natural logarithm. There is no
  `log(x, base)` form yet.

Both take a `float` only; `exp(1)` is an error, write `exp(1.0)` or
`exp(float(n))`. They never fail at runtime. Like float `/` and `**`, they
follow IEEE 754: `log(0.0)` is `-inf`, `log(-1.0)` is `nan`, and `exp(1000.0)`
is `inf`. (Python raises an error for those; that is a known difference.)

### Operators and conversions at a glance

| | int | float | str | bool | list |
|---|---|---|---|---|---|
| `+` | yes (traps) | yes | concatenate | no | concatenate |
| `-` `**` | yes | yes | no | no | no |
| `*` | yes | yes | `str * int` repeats | no | no |
| `//` `%` | yes (floor) | no | no | no | no |
| `/` | no | yes | no | no | no |
| `==` `!=` | yes | **no** | yes | yes | if elements do |
| `<` `<=` `>` `>=` | yes | yes | yes (by code point) | no | no |

### Format specs

A format spec goes after a `:` in an f-string placeholder, as in `{n:>8,}`.
The grammar is:

```text
spec      := [align] ["0"] [width] [","] [precision]
align     := "<" | ">"
width     := digit+            (no leading zero)
precision := "." digit+ "f"
```

At least one part must be present. Each spec produces exactly the text Python
produces for the same value and spec, and everything outside this grammar is a
compile error.

- `<` left-aligns and `>` right-aligns within `width`, padding with spaces.
  Numbers right-align and strings left-align when there is no `align`.
- `width` is the minimum width in code points. Longer text is never truncated.
- `0` pads an `int` with zeros after the sign. It needs a `width` and can't be
  combined with an `align` or with `,`: `{n:05}` is `-0042` for `-42`.
- `,` puts a comma every three digits of an `int`: `{n:,}`.
- `.Nf` (`N` from 0 to 100) formats a `float` with `N` decimals, rounding the
  exact binary value to even, like Python: `{x:.2f}`. With a width,
  `{x:>8.1f}`.

| Type | align and width | `0` | `,` | `.Nf` |
|---|---|---|---|---|
| `int` | yes | yes | yes | no (`{float(n):.1f}`) |
| `float` | yes | no | no | yes |
| `str` | yes | no | no | no |
| `bool`, optionals, `Date`, `DateTime`, records (including `record X(Base)`), lists | no spec | | | |

For a type that takes no spec, convert first: `{str(flag):>6}`.
Not supported: `^` centring, fill characters, signs, `#`, `_`, `=`,
presentation types (`d`, `e`, `%`, `x`), computed widths (`{x:>{w}}`),
`!r`, and `{x=}`.

## 5. Runtime failures

Ouro's design rule is that if an operation can fail, the type says so. A few
failures remain at runtime. They are the ones where the program was correct
as written but the data went outside the bounds it was designed for. Each
one stops the program immediately, so it never keeps running with a wrong
answer. The program prints one line to standard error and exits with status
101:

```text
runtime error: integer overflow at program.ouro:14:12
```

| Failure | Message | Avoid it with |
|---|---|---|
| `int` overflow in `+`, `-`, `*`, `**`, `sum`, unary `-`, `int(x)` out of range | `integer overflow at FILE:LINE:COL` | `checked_add`, `checked_sub`, `checked_mul`, `checked_pow` |
| `//` by zero | `division by zero at FILE:LINE:COL` | check the divisor, or `checked_div` |
| `%` by zero | `modulo by zero at FILE:LINE:COL` | check the divisor, or `checked_mod` |
| `int ** negative` | `negative exponent in `**` on `int` at FILE:LINE:COL` | `checked_pow` |
| `int(x)` of a `nan` | `can't convert `nan` to `int` at FILE:LINE:COL` | check the value is finite before converting |
| recursion too deep (not a self tail call) | `stack overflow (recursion too deep)` | a self tail call, which is a loop |
| out of memory | `out of memory` | work on less data |

Float arithmetic never fails: `1.0 / 0.0` is `inf` and `0.0 / 0.0` is `nan`,
as in IEEE 754. Only a list index, a missing value or a bad parse can be
absent, and those are `T | None`, so the compiler makes you handle them.
