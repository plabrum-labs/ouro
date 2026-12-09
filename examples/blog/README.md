# blog

Two models, users and posts, in an in-memory SQLite database, queried with
conditions built from the models' fields.

## Run it

```
ouro run examples/blog/main.ouro
```

## What it uses

- `model User(table="users"):` and `tx.add(...)` from the `orm` library; the
  macro makes each record `implements Model[UserId]`, a contract with a type
  parameter for the id type.
- `def key_of[K, T: Model[K]](row: T) -> K`: generic code over such a
  contract. `K` is not passed; the call infers it from `T`'s implementation.
- `Post.likes` outside a call is a prelude `Field[Post, int]` with `.name` and
  `.get(row)`.
- Operator contracts: `Post.likes > 3` calls the `Gt` hook of `Field` and builds
  a `Condition`, which `&`, `|` and `~` combine. `tx.select_where(cond)` turns it
  into SQL with bound parameters. A `Condition` isn't a `bool`, so `if cond:`
  is an error.
- `User implements Label:` outside the declaration: the contract is local, and
  the models are written by `model`. A column's type must be `SqlValue`.
- `with transaction(db) as tx:` and `tx.delete(row)`.
