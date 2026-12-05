# payroll

A monthly payroll run for March 2026. Eight employees are embedded in the
program: salaried (annual salary) and hourly (rate and hours per week,
overtime above 40 h at 1.5x), each with a start date. For each employee it
prints a payslip (gross, each deduction by rule id, net, aligned), then the
totals for the run, then who was skipped and why.

## Run it

```
ouro run examples/payroll/main.ouro
```

## Files

- `cents.ouro`: `record Cents(int)`, the rounding helper, money formatting.
- `model.ouro`: `Period`, `Pay` (an enum), `Employee`, working days, gross pay.
- `deductions.ouro`: the `DeductionRule` contract, the app-owned catalog, `deduct`.
- `rules.ouro`: three `module ... implements DeductionRule` rules.
- `main.ouro`: the roster, the pipeline, and the printing.

## Rules of the calculation

Everything is integer cents. **Every division rounds half up**
(`round_div(n, d) = (2n + d) // 2d`, `cents.ouro`), once per quantity:

- Salaried, full month: `annual / 12`, rounded.
- Hourly, full month: weekly pay in half-cents (`2*rate*min(h,40) +
  3*rate*max(h-40,0)`, exact), times 52, divided by 24, rounded once.
- Starting mid-month: gross `full * worked / total` rounded, where `worked`
  is the Monday-to-Friday days from the start date (inclusive) to month end
  and `total` is the working days in the month (22 in March 2026). No
  holidays. A start date on or before the 1st is a full month.
- Pension: 5% of gross. Health: 3% of gross, capped at $75.00. Income tax:
  0% up to $1,500, 12% from $1,500 to $4,000, 22% above, summed over the
  brackets and rounded once. Every deduction is computed on gross, and
  rounded half up on its own, so the totals are sums of the rounded amounts.

## What it uses

- **A distinct type that never mixes with `int`**: `record Cents(int)`.
  Adding a plain number is a compile error:

  ```
  error: can't use `+` on `Cents` and `int`
    --> payroll.ouro:6:24
     |
   6 |     with_bonus = gross + 5000
     |                        ^
     |                  ----- this is `Cents`
     |                          ---- this is `int`
  ```

  Arithmetic is on `.value`, wrapped back with `Cents(...)`.
- **A third contract**, `DeductionRule`, with a required `id` and one hook,
  three stateless implementations, and an app-owned catalog. A duplicate id
  is a typed `DuplicateRuleId` error (the first thing `main` prints).
- Enums with payloads (`Pay`, `SkipReason`), nested `match`, records and
  `replace`, `raises` with `except`, `Date` (`Date.of`, comparison, `.day`),
  top-level constants (`ROSTER`, `BRACKETS`), recursion with list patterns,
  comprehensions, `join`, f-string format specs (`{x:<12}`, `{n:,}`).
- Bad data as a typed result: `Date.of(2026, 2, 30)` is `None`, and the
  employee shows up under "Skipped" instead of crashing the run.

## What was awkward

- **The catalog was written by hand a third time** (request 038). About 25
  lines, almost all copied. This meets JC-012's "third contract" trigger.
- **`Date` weekday and two-argument `min`/`max`** (requests 039, 040) were
  awkward and are now built (JC-021, JC-022). `is_workday` uses `d.weekday < 5`
  (Monday is 0) instead of a 9-line civil-calendar function, and the caps are
  `min(raw, 7500)` and `min(hours, 40)`. `Date.of` still returns an optional,
  so `is_workday` checks it; `Period` still carries `days` by hand (no
  days-in-month).
- **No `for`** (existing request 012): printing is comprehensions + `join`,
  and splitting the roster into slips and skips is a recursive `process`
  with a one-line `except`.
- **Constructors need field names** even for a one-line roster, so `main`
  has a small `hire(...)` wrapper to keep the table readable.
- Names can't be rebound: building a list in steps needs a new name each time
  (`head`, `body`), and `split` is a built-in name.
- The editor typing check shows the known `case [` cascade in the two files
  with list patterns (`deductions.ouro`, `rules.ouro`); budgets use the
  measured numbers (task 038 is fixing it).

## How `expected.stdout` was checked

By an uncommitted Python script that recomputes everything from the rules
above using `datetime` for the working days and `Fraction` for the rounding;
`ouro run` matched it byte for byte.
