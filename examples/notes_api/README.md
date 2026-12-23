# notes_api

A small notes API over an in-memory SQLite database:

- `GET /notes/{id}`: one note and the actions offered on it, or a 404;
- `POST /notes/lists/notes`: notes by the page, with search, sorts and filters;
- `POST /notes/create`: adds a note from a JSON body (a bad body is a 422);
- `POST /notes/{id}/pin`: pins a note. A pinned note doesn't offer it (403),
  and a locked one refuses with a reason (409).

`notes.ouro` has the model, the dependencies, the actions and the routers.

## Run it

From this folder, `just run` calls the API in process and prints each status
and body; `just test` compares that with `expected.stdout`.

## Serve it

From the repository root:

```
just run examples/notes_api/server.ouro
```

Then, in another shell:

```
curl localhost:8080/notes/1
curl localhost:8080/notes/lists/notes -d '{"limit": 2, "offset": 1}'
curl localhost:8080/notes/lists/notes -d '{"search": "the", "sorts": [{"column": "title", "direction": "desc"}]}'
curl localhost:8080/notes/lists/notes -d '{"filters": [{"column": "pinned", "value": true}]}'
curl localhost:8080/notes/create -d '{"title": "buy milk"}'
curl -X POST localhost:8080/notes/1/pin
curl -X POST localhost:8080/notes/4/pin
```

Ctrl-C stops the server. The notes are gone with it.
