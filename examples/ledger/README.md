# Ledger

The v1 milestone 4 demo: a small double-entry ledger with posting rules. An
invoice is drafted, approved in February, and corrected in March after
February has closed. The invoice's rule returns the *complete* posting every
time; the platform works out the difference and posts only that.

Run it from the repo root:

    ouro run examples/ledger/main.ouro

The output is the trace in `expected.stdout`, which the examples test checks.

## Files

- `ledger.ouro`: the platform. `Entry`, `PostedEntry`, `Ledger`, the
  `PostingRule[Source]` contract, `PostingDescriptor`, `PostingCatalog`
  (built by `build_catalog`, which is `-> PostingCatalog[S] raises
  DuplicateRuleId`), validation of rule output, the engine-owned `diff`,
  `commit`, and the closed-period policy. It knows nothing about invoices.
- `invoices.ouro`: the domain. `InvoiceId`, `Line`, `Invoice`,
  `InvoiceState` (`Draft` / `Approved(on: Date)`), and the
  `posting InvoiceRecognition(Invoice)` rule.
- `main.ouro`: the app. It builds its catalog explicitly and runs the six-step
  scenario.

## How the closed-period policy works

`Ledger.closed_before` is the first day of the first open period. An entry
effective before that date is posted with its accounting date moved to that
day. The `PostedEntry` keeps the entry as the rule asked for it, so the
original effective date is still there, and an adjustment is any posted entry
whose accounting date differs from it. When the engine compares a rule's
output with the ledger, it uses the original dates, so after the adjustment
is committed the diff is empty.

## Language parts it uses

Records and generic records, enums with data (`InvoiceState`, `Account`),
a record that wraps a value (`record InvoiceId(str)`), `Date` with comparison, `raises` with `try`/`except`, list patterns and
comprehensions, tail recursion, contracts, the `posting` form with its
generated `descriptor`, multi-module imports, `replace`, and f-string format
specs.

## What was awkward

- No `for` statement, so printing a list is a comprehension plus a
  hand-written `join_with` (the built-in `join` isn't on this branch yet).
  See request 012.
- Imports can't wrap over lines (017), adjacent string literals don't join
  (018), and a literal date needs an `is None` check (019).
- `Account` lives in `ledger.ouro` rather than the domain: the platform's
  `Entry` refers to it, and the domain imports the platform, so putting it
  in `invoices.ouro` would be an import cycle.
- Ouro has no map type yet, so the `diff` groups entries by date and account
  pair with lists and recursion. It is fine at this size.
- Only one rule is in the catalog. A second rule on the same invoice would add
  its own adjustment to the trace and hide the single 2,000-cent adjustment
  the milestone calls for.
