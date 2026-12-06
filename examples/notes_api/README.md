# notes_api

A small notes API written with the `web` forms: a `group` that loads a note by
id, a `detail`, a `listing` (paged by the form), and two actions (`create`,
and `pin`, which is only `available` for notes that aren't pinned and can
return a `Conflict`). `main` drives it with a few `handle(Router(...),
Request(...))` calls and prints each status and body, including a missing
note, a bad body and an unavailable action.

The routes are in `notes.ouro`. `main.ouro` calls them in-process, and
`server.ouro` serves them over HTTP.

## Run it

```
ouro run examples/notes_api/main.ouro
```

The output is `expected.stdout`, which the examples test checks.

## Serve it

```
ouro run examples/notes_api/server.ouro
curl localhost:8080/notes/1
curl -X POST localhost:8080/notes/actions/create -d '{"title": "buy milk"}'
```

Ctrl-C stops it.
