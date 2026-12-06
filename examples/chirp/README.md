# chirp

A small Twitter-like API written with the `web` and `orm` forms: users, posts,
replies, likes and follows, with bearer-token sign-in. It is adapted from the
chirp sections of `docs/web-forms.md`, `docs/orm.md` and `docs/serve.md`.

The modules are flat. `models.ouro` has the tables, `schemas.ouro` the JSON
records and errors, `dao.ouro` the queries, and `transformers.ouro` turns rows
into schemas. `auth.ouro` has the `Token` table, the `me` dependency and the
`signed_in` guard. `config.ouro` gives the database URL. `posts.ouro` and
`users.ouro` are the groups and their forms, and `app.ouro` is the `Router`.

`main.ouro` seeds an in-memory database with three users, a token each, a few
posts, a reply and a follow. Then it runs plain test functions in order through
`handle(APP, Request(...))` and prints each `METHOD path -> status body`. They
cover sign-in (401), a missing post (404), a bad body (422), liking twice (403),
a post with replies that can't be deleted (409), timelines, listings with
search and filters, and following.

## Run it

```
ouro run examples/chirp/main.ouro
```

The output is `expected.stdout`, which the examples test checks.

## Serve it

```
ouro run examples/chirp/app.ouro
curl -H 'Authorization: Bearer alice-secret' localhost:8080/posts/1
```

The database is in memory, so a served app starts empty and nobody can sign
in. Change `config.ouro` to a file path such as `"chirp.db"` to keep data,
and add users and tokens to it. There is no login endpoint yet.

## Cut from the docs

- Docstrings on `detail`, `listing` and `action` forms are not supported yet.
- No timestamps: `posted_at` and `joined_at` are gone from the models,
  schemas and filters.
- Dependencies and guards are on each group, so every module checks on its
  own, and the tests can't swap the database.
