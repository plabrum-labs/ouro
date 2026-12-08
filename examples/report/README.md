# report

A sales report from CSV-like text. Ouro has no file I/O, so the "file" is a
string constant `DATA` with lines of `region,product,units,unit_cents`.

1. Each line is parsed with `split`, `strip` and `parse_int` (the first two are `str` methods). Blank lines are
   ignored; a bad line (wrong field count, a non-numeric or negative number)
   is skipped and reported with its line number.
2. Units and revenue are totalled per region and per product, sorted
   alphabetically, and printed as aligned tables with a grand total.

## Run it

```
ouro run examples/report/main.ouro
```

## What it uses

- The `str` methods `split` and `strip`, and the built-in `parse_int` (JC-010, JC-013);
  `parse_int` returns `int | None`, so `except:` turns a bad number into an
  `Err`. `parse_int` stays strict, so `strip` is called explicitly and
  `east,gadget, 5,1999` is accepted.
- Matching a list's shape: `case [region, product, units_text, price_text]`
  checks the field count and names the fields in one step, and
  `case fields` catches every other length.
- `-> Sale raises SaleError`, recursion over lists (`case [first, *rest]`), records.
- f-string format specs (`<10`, `>8,`, `>14`, `02`) for the table.

## What was awkward

- **No sorting, no map** (request 031, JC-014). Totals live in a `list[Total]`, and
  `add_to` recurses to update a matching name or insert at the sorted
  position. It works, but it's quadratic and is the longest function here.
- **Embedded data** (request 032, JC-015). There is no multi-line literal, so
  `DATA` is `"\n".join([...])` with one string literal per line. It reads
  fine; a blank line is `""`.
- **No loops**, as designed: walking the lines with a line number is a
  recursive function that carries the number and the good sales along.
- **Records need named fields**, so each constructor call repeats every
  name (`Total(name=name, units=units, cents=cents)`).
- Lists can't be printed, so the tables are built with `"\n".join(...)` and printed as
  one string.
