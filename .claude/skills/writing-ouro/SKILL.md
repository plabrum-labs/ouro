---
name: writing-ouro
description: How to write Ouro code (.ouro files): programs, examples, test inputs and shipped library modules. Use before writing or editing any .ouro file, or when an Ouro program won't compile. Ouro looks like Python but isn't: no loops, no reassignment, no truthiness, no default parameters, errors as checked `raises`. This lists what works, the Python habits that don't, and what to write instead.
---

# Writing Ouro

Ouro is statically typed and functional, with Python's syntax. Python habits mostly carry over; where they don't, the compiler usually says what to write instead. Read its errors and notes before guessing.

For style, read a program in `examples/` close to what you're writing: `orders` (records, enums, errors), `calc` (a parser and an evaluator), `ledger`, `todo`, `chirp` (web and ORM).

## Workflow

```sh
just check path/main.ouro   # errors and warnings only, fast
just run path/main.ouro     # check, compile, run
cargo run -q -p ouro -- fmt path/main.ouro   # format in place; `fmt --check` to verify
```

A program is a `.ouro` file with `def main() -> None:`, which can't raise. Sibling files are modules: `from model import Order, submit`. Shipped modules come the same way: `from json import Json`, `from orm import model`.

## What works (all of this compiles)

```python
LIMIT = 3                          # top-level constant
type Names = list[str]             # alias


record Point implements Eq, Show:  # Eq gives ==, Show gives .show()
    x: int
    y: int = 0                     # field defaults must be constants

    property norm1(self) -> int:
        return abs_int(self.x) + abs_int(self.y)

    def moved(self, dx: int) -> Point:   # methods take self first
        return replace(self, x=self.x + dx)   # copy with changes


record OrderId(int)                # a distinct type over int: OrderId(5), id.value


enum Shape:
    Circle(r: float)
    Square(side: float)
    Empty


record TooBig:                     # an error is any record
    n: int


record Negative:
    n: int


contract Describe:
    def describe(self) -> str


def abs_int(n: int) -> int:
    return n if n >= 0 else 0 - n


def area(s: Shape) -> float:
    match s:                       # exhaustive; no `case _` needed when all are covered
        case Circle(r):
            return 3.14 * r * r
        case Square(side):
            return side * side
        case Empty:
            return 0.0


def check(n: int) -> int raises TooBig | Negative:   # several errors: `|`
    if n < 0:
        raise Negative(n=n)
    elif n > LIMIT:
        raise TooBig(n=n)
    return n


def total(xs: list[int], acc: int) -> int:   # iteration is recursion; tail calls become loops
    match xs:
        case []:
            return acc
        case [first, *rest]:
            return total(rest, acc + first)


def describe_all[T: Describe](xs: list[T]) -> list[str]:   # generic with a contract bound
    return [x.describe() for x in xs]


def opened(name: str) -> str lends:       # a lender: the code after yield is cleanup
    _ = yield name
    print(f"close {name}")


def main() -> None:
    evens = [x * 10 for x in range(6) if x % 2 == 0]
    print(join([str(e) for e in evens], ", "), sum(evens), len(evens))
    print(evens.map(fn(x) => x + 1).fold(0, fn(a, b) => a + b))
    found = evens.find(fn(x) => x > 15)    # int | None
    if found is not None:                  # narrowing
        print(found + 1)
    n = parse_int("42") except: return     # one-line except after a binding
    first = evens[0] except: return        # indexing gives T | None
    print(f"{n:05} {1.5:.2f}", first, "b" in ["a", "b"], "hello".contains("ell"))
    try:
        print(check(9))
    except TooBig as e:
        print(f"too big: {e.n}")
    except Negative:
        print("negative")
    with opened("f") as f:
        print(f)
    _ = check(1) except: return            # a result you don't need: `_ =`
```

## Python habits that don't work

| Habit | Write instead |
|---|---|
| `x = x + 1`, `total += x`, rebinding any name, shadowing a parameter | A new name (`next_total`), or recursion with an accumulator parameter. |
| `for`/`while` loops | Comprehensions, `xs.map`/`filter`/`fold`/`find`/`any`/`all`, `range(n)`, or recursion with `match xs: case [first, *rest]:`. |
| `if xs:`, `if s:`, `if n:` | `if len(xs) > 0:`, `if s != "":`, `if n != 0:`, `if x is not None:`. |
| `xs[-1]`, `xs[1:]`, slicing | No negative indexing or slicing. Use `match` list patterns, or recursion over an index. |
| `y = xs[i]` used as an `int` | `xs[i]` is `T \| None`: `y = xs[i] except: return ...`, or check `is not None`. |
| `lambda x: ...` | `fn(x) => ...` |
| `def f(x, n=1)` | No parameter defaults on functions (only record fields have defaults). Pass every argument, or take a record. |
| A method without `self` | Not allowed in records you write, except a contract's static hooks. Use a top-level function. |
| `def m[T](self, ...)` generic method | Not supported. Use a generic top-level function. |
| `for i, x in enumerate(xs)`, `[a for a, b in pairs]` | A comprehension binds one name; no `enumerate`/`zip`. Match the tuple in a helper. |
| `print(xs)`, `print(record)` | `print` takes `int`, `float`, `bool`, `str` and optionals of those. Use `join(...)`, `x.show()` (with `implements Show`) or an f-string. |
| `"x" in s` | `s.contains("x")`; `in` is for lists. |
| `raises A, B` | `raises A \| B`. To bind the error, use `try` with one `except` per type; a one-line `except e:` can't bind more than one type. |
| `raise E from c` | Put the cause in a field of the error. |
| `{"a": 1}` dicts, sets | Not in the language. Use `list[tuple[str, V]]` and a lookup function, or records. |
| `s.split(",")`, `", ".join(xs)`, `s.strip()` | Functions: `split(s, ",")`, `join(xs, ", ")`, `strip(s)`, `chars(s)`. |
| Ignoring a result: `f()` | `_ = f()`. A function returning `None` can be called as a statement. |
| `x == 1.0` on floats, `==` on your records | `float` isn't `Eq`. A record or enum needs `implements Eq`; a `record X(int)` compares like its base. |

## Built-ins

- Functions: `print`, `len`, `str`, `int`, `float`, `range(stop)`/`range(start, stop)`, `sum`, `max`/`min` (return `T | None`), `join(parts, sep)`, `split(s, sep)`, `strip(s)`, `chars(s)`, `parse_int(s) -> int | None`, `replace(record, field=v)`, `checked_add`/`checked_sub`/`checked_mul`/`checked_div`/`checked_mod`/`checked_pow` (return `int | None`), `now()`, `exp`, `log`.
- `list[T]` methods: `map`, `filter`, `fold(init, f)`, `find`, `any`, `all`, `sorted()`, `sorted(key=f)`; `xs + ys` concatenates.
- `str` methods: `contains`, `startswith`, `endswith`, `lower`. f-strings take format specs: `{n:05}`, `{x:.2f}`.
- Dates: `Date.of(y, m, d)`, `DateTime.of(...)`, `d.year`, `d.month`, `d.day`, `d.weekday`.
- Contracts in the prelude: `Eq`, `Show`, and `Outcome` (`Ok`/`Failed`, what a lender's `yield` returns).

The only runtime traps are integer overflow, division by zero, stack exhaustion and out of memory. Anything else that can fail must say so in its type (`T | None`, `raises`), or the program is rejected.

## Shipped modules

Read the module's source in `compiler/src/driver/source/library/<name>.ouro` before using it:

- `json`: `implements Json` on records and enums, `encode`/`decode`.
- `checks`: validation rules that raise `Invalid`.
- `deps`: `Scope` and `dependency`.
- `orm`: `connect`, `transaction`, `create_tables`, `model`, and `session.add/update/delete` (import `add`, `update`, `delete`).
- `legacy_web`, `legacy_orm`, `legacy_deps`: the old compiler-known framework that `examples/chirp` uses, being replaced.

## Examples

`examples/NAME/` holds `main.ouro`, `expected.stdout`, `README.md` and a `justfile` (`just run`, `just test`, `just update`). An example is a program someone would write, not a feature checklist. It should run in well under a second. Check `expected.stdout` by hand.

This skill describes the language as it is now. When a feature lands (see `compiler/src/constructs/macros/PLAN.md`), update the tables above in the same change.
