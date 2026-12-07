# JSON: Records on the Wire

Status: `Json`, `encode`, strict `decode` and wire names (`Names.Camel`) are built (OURO-19, OURO-20), and `Json` is a derive macro over a contract (2a, 2026-12-07). Everything else here is a sketch, and the syntax is provisional.

This is Ouro's small version of pydantic. It replaces the `schema` form that `web-forms.md` sketched. There is no schema form: a schema is a record that implements `Json`, and a rule on a value lives in the value's type.

## Goals

- **No new declaration.** Records, single-value records and contracts already exist. `Json` is a contract with a derive macro, written in Ouro, like `Eq` and `Show`.
- **Checked once, at the edge.** A value that has been decoded or constructed is valid. Code that receives a `Handle` never checks it again.
- **Rules are ordinary code.** A rule is a function that raises. Rules combine by calling them in order, and a rule used in many places is a type used in many places.
- **Strict decoding.** Nothing is coerced. Every problem in a request is reported at once.

## A schema is a record

```python
from json import Json

record NewUser implements Json:
    """Sign-up form."""
    handle: Handle
        """Shown as @handle."""
    email: Email
    bio: str = ""
    tags: list[Tag] = []
```

`Json` is a contract with the hooks `to_json` and `from_json`, and `encode` and `decode` written once on top of them. `implements Json` runs the contract's derive macro, which writes the two hooks from the fields. A hook written by hand is kept. The record gets:

| Generated | Does |
|---|---|
| `NewUser.decode(text)` | Parses JSON text into a `NewUser`. Raises `ValidationError`. |
| `user.encode()` | Returns JSON text. |
| `user.to_json()`, `NewUser.from_json(value, path)` | The hooks: a `JsonValue` out, a `Decoded[NewUser]` (the value, or every problem) in. |

Every field's type must be `Json` too. If one isn't, the compiler says so at the declaration, the same way it does for `Eq`:

```
error: NewUser can't implement Json
  models.ouro:4   field `author` has type User, which isn't Json
```

That is the whole rule that keeps database models out of APIs. A model doesn't implement `Json`, so it can't be a field.

Generic records work like `Eq`: `record Page[T] implements Json` is `Json` when `T` is.

Properties aren't encoded. A computed value that belongs on the wire goes in a field of the output record.

## Checked types

*Status: checked types work at runtime (the constructor and `replace`). Constants are checked at compile time (OURO-18), and decoding runs `check` and reports a failure as a problem (OURO-19).*

A rule on a value belongs to a type. A single-value record (`record X(base)`) is the usual home for one:

```python
from checks import Checked, Invalid, length, matches

record Handle(str) implements Checked:
    """3 to 20 lowercase letters, digits or underscores."""
    def check(self) -> None raises Invalid:
        length(self.value, 3, 20)
        matches(self.value, "[a-z0-9_]+")

record Email(str) implements Checked:
    def check(self) -> None raises Invalid:
        matches(self.value, ".+@.+")
```

- **`Checked` has one hook, `check`.** It raises `Invalid` with a message, or returns.
- **Every way of making the value runs it:** the constructor (`Handle("phil")`), `replace`, and decoding. The constructor of a checked type `raises Invalid`.
- **Constants are checked when the program compiles.** `Handle("phil")` doesn't raise, and `Handle("Phil!")` is a compile error. Only values known at runtime raise.
- **A single-value record gets `Eq`, ordering and `Json` from its base.** `Handle` encodes as a plain string, with no `implements Json` needed.
- **Rules that span fields** go on the record itself:

```python
record DateRange implements Json, Checked:
    start: Date
    end: Date

    def check(self) -> None raises Invalid:
        if self.end < self.start:
            raise Invalid(message="end is before start")
```

A check is code. Describe what it requires in the type's docstring, as `Handle` does.

### Rules from the `checks` library

Each one is a plain function that raises `Invalid` with a readable message.

| Function | Message when it fails |
|---|---|
| `length(s, min_len, max_len)` | `must be 3 to 20 characters` |
| `matches(s, pattern)` | `must match [a-z0-9_]+` |
| `between(x, low, high)` | `must be between 1 and 65535` (any `Ord` type: `int`, `float`, `str`, `Date`, `DateTime`) |
| `max_items(xs, n)` | `must have at most 5 items` |

Your own rule is another function that raises `Invalid`. Combining rules means calling them one after another.

`matches` always matches the whole string, so `[a-z]+` accepts `abc` and rejects `abc1`. There are no `^` or `$` anchors. `decisions.md` lists the supported syntax.

`Invalid` is `record Invalid:` with one field, `message: str`. A rule raises it as `Invalid(message="...")`, and a handler reads `e.message`. The decoder adds where it happened.

## Decoding

```python
user = NewUser.decode(body)
```

The decoder is strict:

- **No coercion.** `"1"` isn't an `int`, and `1.0` isn't an `int` either. A `float` field accepts `1`.
- **Unknown fields are rejected.**
- **A missing field takes its default.** A missing field with no default is a problem, even when its type is `T | None`.
- **`null` is accepted only for `T | None`.**
- **Checks run after the shape is right.** A field's check runs once that field has decoded, and the record's own check runs once every field has.

### ValidationError

Decoding collects every problem and raises one error:

```python
record Problem implements Json:
    path: str        # "handle", "author.handle", "tags[2]", or "" for the whole value
    message: str

record ValidationError implements Json:
    problems: list[Problem]
    status: int = 422
```

```json
{"problems": [
  {"path": "handle", "message": "must be 3 to 20 characters"},
  {"path": "email", "message": "missing"},
  {"path": "nickname", "message": "unknown field"},
  {"path": "tags[1]", "message": "expected a string, got a number"}
], "status": 422}
```

Text that isn't JSON at all is one problem with the path `""`.

## Types on the wire

| Ouro type | JSON |
|---|---|
| `str` | string |
| `int` | number with no fractional part, within 64 bits |
| `float` | number |
| `bool` | `true` / `false` |
| `T \| None` | the value, or `null` |
| `list[T]` | array |
| `Date` | `"2026-02-14"` |
| `DateTime` | `"2026-02-14T09:30:00Z"`. A time zone (`Z` or an offset) is required. |
| `record X(base)` | the base value |
| a record that implements `Json` | object |
| an enum with values (`enum Account(str)`) | the value |
| an enum without payloads or values | the case name, as a string |
| an enum with payloads | `{"type": "Approved", "on": "2026-02-14"}` |

Enums opt in like records: `enum InvoiceState implements Json`. Tuples and functions aren't `Json`. Use a record.

## Wire names

Field names go on the wire as written (`Names.AsWritten`, the default). To change the naming, pass an option. Don't change the type:

```python
post.encode()                         # {"like_count": 3}
post.encode(names=Names.Camel)        # {"likeCount": 3}
Post.decode(text, names=Names.Camel)
```

A web app sets it once (`Router(groups=[...], names=Names.Camel)`), and every endpoint and the test client use it. Paths in a `ValidationError` use the wire names.

## Outside the web

Nothing here needs a server. Loading a config file:

```python
record Port(int) implements Checked:
    def check(self) -> None raises Invalid:
        between(self.value, 1, 65535)

record Config implements Json:
    database: str
    port: Port = Port(8080)
    admins: list[Handle] = []

def load_config(text: str) -> Config raises ValidationError:
    return Config.decode(text)
```

`Port(8080)` is a constant, so the default is checked when the program compiles.

## Compile-time checks

- **A field that isn't `Json`** in a record that implements `Json`, reported at the field.
- **A `check` with the wrong signature,** or one that can raise something other than `Invalid`.
- **A constant that fails its check,** including a field default.
- **Two fields with the same wire name** after the naming option is applied (`user_id` and `userId` with `Names.Camel`).

## Deferred

- **Renaming one field** (pydantic's `alias`).
- **Query-string decoding.** Listings take a JSON body at `POST .../query` (see `web-forms.md`).
- **JSON Schema and API docs.** Generating a schema document from a record (with its docstrings as descriptions, and checks as keywords like `minLength`) waits until something needs it.
- **Partial records for updates** (pydantic's optional-everything copies). When an update needs "omitted", "cleared" and "set", use a three-case enum, as `decisions.md` says.
- **Lenient decoding** (pydantic's lax mode).
- **Decoding top-level lists or values.** For now, the value at the top is a record.

## Assumed language additions

- `record X(base)`, the single-value record that replaces `newtype`.
- A docstring under a record field.
- Hooks whose code the compiler generates for a built-in contract (`Json`), as it does for `Eq`.
- A built-in `Checked` contract that construction, `replace` and decoding all run.
- `DateTime`.

## Alternatives considered

- **A `schema` form.** Rejected: everything it added (encoding, descriptions, keeping models out) fits in a contract on a record, so it was a second kind of record.
- **`where` rules on fields** (`handle: str where 3 <= len(handle) <= 20, "msg"`). Rejected: field lines got hard to read, the rules couldn't be reused, and it was new syntax.
- **Rules as a list on the field** (`field(rules=[length(3, 20)])`, like pydantic's `Field`). Rejected: noisy, and still not reusable.
- **Checking rules only when decoding.** Rejected: a value built in code could then be invalid, and every reader would have to wonder.
- **Wire naming in the type** (per record or per field). Rejected: naming is a choice of the app, not of the data.
- **Coercing values** (`"1"` to `1`, as pydantic does by default). Rejected: strict is easier to reason about, and clients can send the right type.
