# Plan: OURO-37, the chirp example with plain-function tests

Goal: add `examples/chirp/` as flat modules adapted from web-forms.md, orm.md and serve.md. `main` runs plain test functions through `handle(Router(...), Request(...))` against an in-memory database that the test swaps in and seeds. The output has no timestamps. Fix only small, clear ORM or web bugs the example turns up, each with a fixture.

TestClient is skipped (Phil). Keep the scope tight: when the example uses something that isn't built, cut the example down. Don't build the feature.

## Decisions

1. **Flat modules.** `models`, `schemas`, `dao`, `transformers`, `auth`, `config`, `posts`, `users` and `app` (`APP` plus a `main` that calls `serve`). `main.ouro` holds the tests. Imports are flat (`from models import Post`, `import dao`).
2. **Swapping the database.** `main.ouro` declares `dependency memory_db(scope=Scope.App) -> DatabaseUrl` that returns `":memory:"`. It builds its own `Router(groups=[posts, users], dependencies=[memory_db, orm.database, orm.session, auth.me], guards=[auth.signed_in], names=Names.Camel)`. It doesn't reuse `APP`.
3. **Seeding.** `seed()` runs once at the start of `main`: `connect(":memory:")`, `create_tables`, then one transaction that adds the users, tokens, posts, replies and a follow. This works because the runtime returns the same connection for the same path, as in `tests/fixtures/web/pass/listing_filters`.
4. **One database for the whole run.** The tests run in a fixed order. Each test prints `-- name`, then a `METHOD path -> status body` line for each request.
5. **Real sign-in.** Requests send `Authorization: Bearer <secret>` using a seeded token. One test sends no token and expects a 401.
6. **No timestamps.** The schemas drop `posted_at` and `joined_at`. Newest-first sorts on `Post.id.desc`, and replies sort on `Post.id`.
7. **Cuts.** Anything unbuilt (beyond a small bug) is cut from the example. The README lists what was cut.
8. **No new syntax**, so no parser, fmt, grammar or LSP changes.

## Steps

1. **Models, schemas, dao, transformers.** Add `examples/chirp/models.ouro`, `schemas.ouro` (with `Unauthorized`, 401), `dao.ouro` and `transformers.ouro`. Check: `just check` on each.
2. **Auth, config, groups, app.** Add `auth.ouro` (`Token`, `Me`, `me`, `signed_in`), `config.ouro`, `posts.ouro`, `users.ouro` and `app.ouro`. Check: `just check` on each, and the formatter check that the examples test uses.
3. **Test runner.** Add `main.ouro` with `memory_db`, `seed()`, the Router helper, a `call(who, method, path, body)` helper, and these tests in order:
   - unauthorized
   - post detail, and a 404
   - create, and a 422
   - like, like again (403), unlike
   - reply and delete (409, 403, 204)
   - timeline
   - replies listing
   - follow: self (422), follow, unfollow, counts
   - users listing
   
   Check: `just run examples/chirp/main.ouro`.
4. **Expected output and README.** Generate `expected.stdout` and read every line by hand. Write a `README.md` like notes_api's. Check: `just test-examples`.
5. **Fix what the example turns up.** For each small, clear bug from steps 1–4, add a minimal fixture under `tests/fixtures/{web,orm,deps,guards}/`, fix it in that construct's folder, and run `just test-construct <name>`. Anything bigger gets the decision 7 treatment.
6. **Docs.**
   - `docs/serve.md`: the status line marks the chirp example (OURO-37) as built, with TestClient not built (skipped). The Testing section points to `examples/chirp/main.ouro`.
   - One-line pointers in the status lines of web-forms.md and orm.md.
   - A judgment-calls entry for these decisions.
   
   Check: `just ci`.

## Out of scope

- TestClient and its typed methods.
- Creating tables at startup, or a dev/prod mode.
- A fresh database per test.
- Login endpoints, and timestamps in responses.
- New syntax, grammar, formatter or LSP work.
