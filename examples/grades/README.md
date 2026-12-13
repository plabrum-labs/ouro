# grades

A course gradebook. The student data is embedded as text lines
(`"ada,92,88,95"`), with a few bad ones. The program prints a per-student
table (name, average, letter grade), the malformed lines with a reason each,
class statistics, a letter-grade histogram, and the students ranked by
average (ties by name).

## Run it

```
ouro run examples/grades/main.ouro
```

## What it uses

- `record Student`, and `enum ParseError` with payload cases
  (`WrongFieldCount`, `NotANumber`, `OutOfRange`), described by a `match`.
- `-> int raises ParseError`: parse errors pass up with no code at the call,
  `except e:` handles one in `parse_all`, and `except:` on `parse_int` raises
  the right `ParseError`.
- `Student | ParseError`: a line parses to one or the other, and
  `case Student as student:` / `case ParseError as error:` takes it apart.
- Matching a list's shape (`case [name, a, b, c]`, `case [first, *rest]`).
- List comprehensions with `if`, `sum`, `len`, `join`.
- `students.sorted(key=fn(s) => (-s.total, s.name))` for the ranking (a
  lambda and a tuple key).
- A `dict[str, int]` of letter counts built by a dict comprehension, read
  with `counts[wanted]` (a `int | None`, so `except:` handles the absent key).
- `bar` is passed as a value that keeps its parameter names and its default:
  `draw: fn(wanted: str, counts: dict[str, int], fill: str = ...) -> str = bar`
  is called with the default, positionally, and with keywords.
- `int implements Describe` outside the declaration, so `best.total.describe()`
  is a method call on an `int`.
- f-string format specs (`<18`, `>8`, `>2`) for alignment.

## What was awkward

- **Ranking** (JC-014) used to be a hand-written insertion sort; OURO-7
  replaced it with `sorted(key=...)`.
- **One decimal place and `"#" * n`** (JC-017, JC-018) were awkward until
  `{x:.1f}` and `str * int` landed: averages are now `float`s printed with
  `.1f`, and bars are `"#" * n`. Letter grades are still computed from the
  integer total (`>= 270`) so rounding can't change a grade.
- **No loops and no indexing that can't fail**: `ranked[0]` is
  `Student | None`, so the statistics use `match ranked: case [best, *_]`
  and a recursive `last`.
- Printing a table means building a `list[str]` and `join`ing it; there are
  no `for` loops to `print` inside.
