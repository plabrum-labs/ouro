# notes_api

A small notes API written with the `web` forms: a `group` that loads a note by
id, a `detail`, a `listing` (paged by the form), and two actions (`create`,
and `pin`, which is only `available` for notes that aren't pinned and can
return a `Conflict`). `main` drives it with a few `handle(Router(...),
Request(...))` calls and prints each status and body, including a missing
note, a bad body and an unavailable action.

## Run it

```
ouro run examples/notes_api/main.ouro
```

The output is `expected.stdout`, which the examples test checks.
