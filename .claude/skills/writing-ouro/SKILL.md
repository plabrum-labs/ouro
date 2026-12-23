---
name: writing-ouro
description: How to write Ouro code (.ouro files): programs, examples, test inputs and shipped library modules. Use before writing or editing any .ouro file, or when an Ouro program won't compile. Ouro looks like Python but isn't: no loops, no reassignment, no truthiness, errors as checked `raises`. This lists what works, the Python habits that don't, and what to write instead.
---

# Writing Ouro

Ouro is statically typed and functional, with Python's syntax. Python habits mostly carry over; where they don't, the compiler usually says what to write instead. Read its errors and notes before guessing.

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
    y: int = 0                     # a field default is any expression that can't raise

    property norm1(self) -> int:
        return abs_int(self.x) + abs_int(self.y)

    def moved(self, dx: int, by: int = 1) -> Point:   # methods take self first; `by` has a default
        return replace(self, x=self.x + dx * by)   # copy with changes

    def origin() -> Point:         # no self: a static method, called as Point.origin()
        return Point(x=0)

    def first[T](self, xs: list[T]) -> T | None:   # a generic method, inferred at the call
        return xs[0]

    def scaled(self, k: int) -> Point: ...   # a stub: signature checked, body not written; calling it is an error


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


contract Model[K]:                 # a contract takes type parameters; `implements Model[UserId]` fixes them
    def key(self) -> K


record Score implements Lt[Score, bool]:   # operator contracts: `a < b` calls `lt`, with any result type
    n: int

    def lt(self, other: Score) -> bool:
        return self.n < other.n


int implements Describe:           # a contract for a type declared elsewhere, in this module or the contract's
    def describe(self) -> str:
        return str(self)


[T: Describe] list[T] implements Describe:   # `[T: C]` declares the parameters
    def describe(self) -> str:
        return ", ".join([x.describe() for x in self])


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


def key_of[K, T: Model[K]](x: T) -> K:   # `K` is inferred from `T`'s implementation
    return x.key()


def opened(name: str) -> str lends:       # a lender: the code after yield is cleanup
    _ = yield name
    print(f"close {name}")


def main() -> None:
    evens = [x * 10 for x in range(6) if x % 2 == 0]
    print(", ".join([str(e) for e in evens]), sum(evens), len(evens))
    for_each = [f"{i}:{x}" for i, x in enumerate(evens)]   # tuple targets; also `a, b = pair`, `zip(xs, ys)`
    stock = {"apple": 3, "pear": 0}      # dict[str, int]; `{}` needs a type from its context
    more = stock.set("fig", 7) | {"pear": 2}   # new dicts; the keys keep their first position
    print(len(more), "fig" in more, more["fig"], more.keys(), more.items())   # `more[k]` is int | None
    print({k: v * 2 for k, v in more.items() if v > 1})
    print(len(evens[1:3]), "hello"[1:])       # slices clamp to the length; bounds can't be negative literals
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
| `xs[-1]`, `xs[-2:]` | No negative indexing or negative slice bounds. Use `xs[len(xs) - 1:]`, `match` list patterns, or recursion over an index. |
| `y = xs[i]` used as an `int` | `xs[i]` is `T \| None`: `y = xs[i] except: return ...`, or check `is not None`. |
| `lambda x: ...` | `fn(x) => ...` |
| `print(record)`, `print(a, b)` | `print` takes one value: `int`, `float`, `bool`, `str`, a list, dict or optional of those, or a type that implements `Display` (`print([1, 'a'])` writes `[1, 'a']`). Use `", ".join(...)`, `x.show()` (with `implements Show`) or an f-string: `print(f"{a} {b}")`. |
| `max(a, b)`, `min(a, b)`, `range(a, b, step)`, keyword arguments to built-ins | `max([a, b])` (a `T \| None`) or `a if a >= b else b`; a comprehension over `range(n)` for a step. The built-ins take positional arguments only. |
| `raises A, B` | `raises A \| B`. To bind the error, use `try` with one `except` per type; a one-line `except e:` can't bind more than one type. |
| `raise E from c` | Put the cause in a field of the error. |
| `d[k] = v`, `d.update(e)`, `d.pop(k)`, `d.setdefault`, `d.get(k, default)` | Dicts are immutable: `d.set(k, v)`, `d | e`, `d.without(k)`; `d.get(k)` and `d[k]` are `V \| None`. Sets don't exist; use a `dict[T, bool]` or a list. |
| `split(s, ",")`, `join(xs, ", ")`, `s.find("x") == -1` | The methods `s.split(",")`, `", ".join(xs)`; `find` returns `int \| None`, check `is None`. |
| Ignoring a result: `f()` | `_ = f()`. A function returning `None` can be called as a statement. |
| `a & b`, `a | b`, `~a` on `int` or `bool` | No bitwise operators. For `bool`, `and`, `or`, `not`. `&`, `|` and `~` are for types that implement `BitAnd`, `BitOr` and `Invert`. |
| `if post.likes > 3:` on a `Field` or other operator-contract result | The result isn't a `bool` (it's a `Condition`): pass it on instead of testing it. |
| `x == 1.0` on floats, `==` on your records | `float` isn't `Eq`. A record or enum needs `implements Eq`; a `record X(int)` compares like its base. |

## Built-ins

- Functions: `print` (one value), `len` (anything `Sized`), `str`, `int`, `float`, `range(stop)`/`range(start, stop)`, `sum` (a list of `int` or `float`; anything implementing `Sum`), `max(xs)`/`min(xs)` (a list of `Ord`; return `T | None`), `enumerate(xs)` and `zip(xs, ys)` (lists of tuples, for comprehension targets), `parse_int(s) -> int | None`, `replace(record, field=v)`, `now()`, and from `math` (`from math import exp, log`): `exp(x)` and `log(x) -> float | None` (`None` for `x <= 0`). The functions of `core` are Ouro in `library/core.ouro`; `print`, `len`, `sum`, `max`, `min`, `range` and `parse_int` are ordinary generic functions there.
- `int` methods: `a.checked_add(b)`, `checked_sub`, `checked_mul`, `checked_div`, `checked_mod`, `checked_pow` return `int | None` instead of trapping.
- Function types may name parameters and mark defaults: `fn(x: int, sep: str = ...) -> str`. A named `def` passed as a value keeps its names and defaults, so `g = join` can be called `g(parts, sep="-")` or `g(parts)`; a lambda has no names. A defaulted parameter must be marked `= ...` in the type to be omitted; a plain `fn(list[str], str) -> str` takes both. A generic `def` passed where a concrete function type is expected is instantiated from it (`run(twice)`); `g = twice` alone can't tell `T`.
- A hook from `T implements C:` outside the declaration is a method of `T` for any `T`: `5.describe()` after `int implements Describe:`. `Page.items` on a generic record is a `Field` whose type arguments come from the context (`x: Field[Page[int], list[int]] = Page.items`).
- `A | B` is a union of records and enums plus at most one other type (`int | ParseError`, `Foo | Problems`), and may add `| None`. `match s:` with `case Circle(r=r):` or `case Square as q:`; after cases for some members, a bare `case x:` binds the rest (`x: int` after `case ParseError as e:` on `int | ParseError`). It has no fields of its own. `int | str` is an error.
- `dict[K, V]`: an immutable, insertion-ordered map. Keys must be `Eq` (an `int`, `str`, tuple, `Eq` record, ...; not `float`). `{k: v}`, `{}` (typed by its context), `{k: f(v) for k, v in d.items()}`; `d[k]` and `d.get(k)` are `V | None`; `k in d`, `len(d)`, `d.set(k, v)`, `d.without(k)`, `d | other` (the right side wins), `d.keys()`, `d.values()`, `d.items()` (lists); `for k in d` goes over the keys. `dict` is a record in `core`. A `Json` record can hold a `dict[str, T]` (a JSON object). Dicts and lists print as Python does (`{'a': 1}`) but don't implement `Show`.
- `list[T]` methods: `map`, `filter`, `fold(init, f)`, `find`, `any`, `all`, `sorted()` and `sorted_by(fn(x) => key)` (elements and keys must be `Ord`; `-x` for descending); `xs + ys` concatenates. `list` is a record in `core`, so the methods are ordinary and take lambdas that may raise (`xs.map(f)` raises what `f` raises).
- `str` is a record in `core`: `s[i]`, `s[a:b]`, `"x" in s`, `len(s)`, `s + t`, `s * n` (not `n * s`), iteration. Methods: `contains`, `startswith`, `endswith`, `find` (`int | None`), `lower`, `upper`, `strip`, `chars`, `split(sep)`, `sep.join(parts)`, `replace(old, new)`, `removeprefix`, `removesuffix`. f-strings take format specs: `{n:05}`, `{x:.2f}`.
- Dates (in scope everywhere, from `library/dates.ouro`): `Date.of(y, m, d)`, `Date.parse(s)`, `DateTime.of(...)`, `DateTime.parse(s)` (these give `... | None`), `d.year`, `d.month`, `d.day`, `d.weekday` (a `Weekday` enum: `d.weekday.show()`), `dt.date`, `dt.hour`, `dt.minute`, `dt.second`, `dt.offset_minutes` (local to the offset). Dates compare, sort, print and key dicts.
- Contracts in `core` (in scope everywhere, never imported): `Eq`, `Show`, `Ord` (`compare(self, other: Self) -> int`: `int`, `float`, `str`, dates, tuples of `Ord` and records over an `Ord` value are `Ord` already; any other record or enum writes `implements Ord, Display` with `compare` and `display` (`Ord` needs `Display` so a `T: Ord` value stays printable), and then `<`, `<=`, `>`, `>=`, `sorted`, `sorted_by`, `max` and `min` work on it; `T: Ord` bounds a generic function, and `T` can be printed), `Iterable[T]` (a comprehension's `for` goes through a list or any `Iterable`; only shipped libraries implement it, user code takes `C: Iterable[T]`), and `Outcome` (`Ok`/`Failed`, what a lender's `yield` returns). Operator contracts, each with its hook: `Equals[O, R]` (`equals`, for `==`), `NotEquals` (`not_equals`), `Lt` (`lt`), `Le` (`le`), `Gt` (`gt`), `Ge` (`ge`), `BitAnd` (`bit_and`, for `&`), `BitOr` (`bit_or`, for `|`) take the right operand's type `O` and return any type `R`; `Invert[R]` (`invert`, for `~`). `Index[I, R]` (`at`, for `x[i]`), `Slice[R]` (`slice(start, stop)`, for `x[a:b]`), `Contains[I]` (`contains`, for `item in x`), `Sized` (`len`, accepted by `len(x)`), `Sum` (`sum_of(xs: list[Self]) -> Self`, accepted by `sum(xs)`) and `Display` (`display`: a record or enum that implements it works with `print`, f-strings and `str(x)`; a `record X(base)` that declares `display` prints through it). `dict`, `list` and `str` implement them (`d[k]` is `V | None`, `k in d` tests keys) (`s[i]` is `str | None`, `"x" in s` is a substring test). `Eq` still means `==` returns `bool`; `and`, `or`, `not` and `is None` are always `bool`. A type implements a contract once. A contract with type parameters has no default hooks yet. An implementation outside the type's declaration (`T implements C:` at the top level) must be in the module of the type, of the contract, or of a type in the contract's arguments, and a type implements a contract once in the whole program; its hooks are reached through `T: C` bounds and operators, not as methods of a concrete type. `record Id(int) implements C` with no hooks shares `int`'s implementation.
- `Record.field` outside a call, for a non-generic record, is a `core` `Field[Record, T]` with `.name` and `.get(row)`. A record's type parameters may go unused by its fields (`Condition[T]`); give them by the expected type. A record can't declare a field and a method with the same name.

The only runtime traps are integer overflow, division by zero, stack exhaustion and out of memory. Anything else that can fail must say so in its type (`T | None`, `raises`), or the program is rejected.

## Shipped modules

Read the module's source in `library/<name>.ouro` before using it:

- `json`: `implements Json` on records and enums, `encode`/`decode`. `int`, `float`, `bool`, `str`, dates, `list[T]`, `dict[str, T]` and `T | None` are `Json` when their elements are; `xs.encode()` works on them.
- `checks`: validation rules that raise `Invalid`.
- `regex`: `from regex import full_match`; `full_match(s, pattern)` matches the whole string and raises `InvalidPattern` for a pattern it can't read.
- `deps`: `Scope` and `dependency`. A dependency declares no name to import: another module writes `import auth` and `auth.user`.
- `macros`: what a macro library writes with: `Syntax`, the views `Param`, `Setting`, `Def`, `FieldDef`, `Definition`, `Use`, `quote: expr` (one line) and `quote name:` + block (multi-line, a statement shaped like `def`) with holes in names, parameters and members, and the builders `Syntax.name`, `Syntax.call`, `use.as_def()`, `use.as_record(...)`. The `extending-the-compiler` skill says how.
- `sqlite`: `connect(path)` opens a `Database` (`":memory:"` for a private one) for `orm`.
- `postgres`: `connect(url)` opens a `Database` on a Postgres server (`"postgresql://user@host/name"` or `"host=... user=... dbname=..."`, no TLS) for `orm`; the same URL gives the same database. `create_tables` creates a table after the tables it references. Both modules name it `connect`, so a program that picks its database by URL imports the modules and qualifies: `import postgres`, `import sqlite`, then `postgres.connect(url) if url.startswith("postgresql://") else sqlite.connect(url)`. Only the imported backends are linked.
- `orm`: `transaction`, `create_tables`, `model` (the record implements `Model[UserId]`; a relationship `author: User` is the column `author_id` plus `post.author`, a `User | None` that is `None` unless the query loaded it), session methods `session.add(User(name="Ann"))`, `session.save(replace(user, name="Bo"))`, `session.delete(row)`, `session.select_where(cond)` and `session.query(Post)` (`query` takes a type, `type[T]`). Queries (import `where`, `load`, `update`): `session.query(Post).load(Post.author).where(author is None or Post.author_id == author).order_by(Post.id.desc()).limit(20).all()`; also `first`, `count`, `exists`, `delete`, `update(likes=0)`, `offset`, `select(Post.id)` (one column: a subquery for `in`, or `.all()`), `map(f)`. `where` takes Ouro: a column compared with a value, `in` a list or a `select`, `is None`, `.contains`/`.startswith`/`.endswith`/`.lower()`/`.upper()`, `len`, with `and`/`or`/`not`; a column may be a related row's one relationship away (`Post.author.handle`, also in a listing's `search=`/`filters=`/`sort=`, `author.handle` on the wire; not in `order_by`); a part that reads no column is worked out first (an optional filter); anything else on a column is a compile error. Outside `where`, `Post.likes > 3`, `==`, `!=`, `<`, `<=`, `>=` build a `Condition`, which `&`, `|` and `~` combine and `query.filter(cond)` takes; the value's type must implement `SqlValue` (`int`, `float`, `bool`, `str`, an id, or `T | None` of them), or it is a compile error.
- A shipped module may declare a runtime function with `extern def f(x: int) -> int` (no body; `_at` in the name passes the caller's location): `orm.ouro` and `core` do.

This skill describes the language as it is now. When a feature lands, update the tables above in the same change.
