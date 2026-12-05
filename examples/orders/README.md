# orders

An order workflow: orders move `Draft` → `Submitted` → `Shipped` or
`Cancelled`, and a catalog of pricing rules (bulk discount, coupon, shipping
fee) quotes each submitted order. The trace prints each transition (or why it
was refused) and an itemised price, e.g. order 1002 is 12 stickers at $3.00
with coupon `SAVE5`: `$36.00`, bulk `-$3.60`, coupon `-$5.00`, shipping
`$4.99`, total `$32.39`.

## Run it

```
ouro run examples/orders/main.ouro
```

## Files

- `model.ouro`: ids, lines, `Order`, the state enum, and the transitions.
- `pricing.ouro`: the `PricingRule` contract, the app-owned catalog, `price`.
- `rules.ouro`: three `module ... implements PricingRule` rules.
- `main.ouro`: builds the catalog and runs the orders.

## What it uses

- **Enums with payloads**: `OrderState` (`Shipped(on: Date)`,
  `Cancelled(reason: str)`) and `TransitionError`; exhaustive `match`.
- **Distinct types** `record OrderId(int)` and `record Sku(str)` that can't
  mix. Passing an `OrderId` where a `Sku` is expected
  (`Line(sku=OrderId(7), ...)`) is a compile error:

  ```
  error: expected `Sku`, found `OrderId`
    4 |     line = Line(sku=OrderId(7), quantity=1, unit_cents=100)
      |                     ^^^^^^^^^^ field `sku` of `Line` is `Sku`
      = note: `OrderId` and `Sku` are distinct types
  ```

  and `a == b` on an `OrderId` and a `Sku` is "can't compare `OrderId` with
  `Sku`".
- **Records and `replace`**; transitions are `-> Order raises TransitionError`
  (you can't ship a cancelled order, cancel a shipped one, or submit an
  empty one), handled with `except`.
- **A second contract**, unrelated to postings: `PricingRule` with a required
  constant `id` and two required hooks, three stateless implementations, and
  a `list[PricingRule]` the app builds explicitly in `main`. Duplicate ids are
  a typed `DuplicateRuleId` error when the catalog is built. Rules apply in
  catalog order to the running subtotal.
- Recursion with list patterns, list comprehensions, f-string format specs.

## What was awkward

- **The catalog is hand-written** (request 024): the duplicate-id check is a
  near copy of the ledger's, since nothing can be generic over contracts.
- **Enum cases need qualifying in expressions** (`TransitionError.EmptyOrder`,
  `OrderState.Draft`) but not in patterns (existing request 022).
- **No `for`** (existing request 012): printing the applied rules needed a
  comprehension plus `join_with`, and `join_with` itself is hand-written
  (existing request 011).
- Payload cases need `Shipped(_)` in patterns even when ignoring the payload;
  clear message, just wordy.
- `Date.of` returns an optional, so `main` has to handle a bad literal date
  (existing request 019).

## How `expected.stdout` was checked

By an uncommitted Python script that recomputes every price from the rules'
definitions and prints the trace independently; its output matched
`expected.stdout` exactly (`diff` clean). It shares my reading of the rules
(e.g. the bulk discount is 10% of the running subtotal, rounded down).
