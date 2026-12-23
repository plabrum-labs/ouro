# chirp

A small Twitter-like API over an in-memory SQLite database. It shows models
with relationships, queries, a signed-in user from a bearer token, actions that
are offered or refused per row, and paged listings.

Every route needs `Authorization: Bearer <token>`, else it answers 401.

- `GET /posts/{id}`: one post and what you can do with it;
- `POST /posts/lists/posts`: all posts, newest first; search on the text and the
  author's handle, filter on `authorId` and `replyTo`;
- `POST /posts/lists/timeline`: your posts and those of the people you follow;
- `POST /posts/lists/replies`: the replies to `{"input": {"post": 1}}`;
- `POST /posts/create`: a new post of 1 to 280 characters;
- `POST /posts/{id}/reply`, `like`, `unlike`, `delete`. Only the author deletes
  a post (403), and not while it has replies (409);
- `GET /users/{id}`: a profile;
- `POST /users/lists/users`: users by handle. `input` may hold `followersOf`,
  `followingOf`, both or neither;
- `POST /users/{id}/follow`, `unfollow`.

An action that isn't offered to you, such as liking twice or following
yourself, is a 403.

## Files

- `models.ouro`: the tables;
- `dao.ouro`: every query and write;
- `schemas.ouro`: the JSON bodies and errors;
- `auth.ouro`: the signed-in user;
- `posts.ouro`, `users.ouro`: actions, details, listings and router of each;
- `app.ouro`: the app router;
- `config.ouro`: the database and each request's transaction;
- `seed.ouro`: three users, their tokens, a few posts and a follow.

## Run it

From this folder, `just run` calls the API in process and prints each status
and body; `just test` compares that with `expected.stdout`.

## Serve it

From the repository root:

```
just run examples/chirp/server.ouro
```

The tokens are `alice-secret`, `bob-secret` and `carol-secret`. In another
shell:

```
A='Authorization: Bearer alice-secret'
B='Authorization: Bearer bob-secret'
curl -H "$A" localhost:8080/posts/1
curl -H "$A" localhost:8080/posts/lists/posts -d '{"search": "bob", "limit": 5}'
curl -H "$A" localhost:8080/posts/lists/posts -d '{"sorts": [{"column": "id", "direction": "asc"}], "limit": 2, "offset": 1}'
curl -H "$A" localhost:8080/posts/lists/posts -d '{"filters": [{"column": "replyTo", "value": null}]}'
curl -H "$A" -X POST localhost:8080/posts/lists/timeline
curl -H "$A" localhost:8080/posts/lists/replies -d '{"input": {"post": 1}}'
curl -H "$A" localhost:8080/posts/create -d '{"text": "from curl"}'
curl -H "$B" localhost:8080/posts/5/reply -d '{"text": "replying"}'
curl -H "$A" -X POST localhost:8080/posts/2/like
curl -H "$A" -X POST localhost:8080/posts/5/delete
curl -H "$B" -X POST localhost:8080/posts/2/delete
curl -H "$A" -X POST localhost:8080/users/3/follow
curl -H "$A" localhost:8080/users/lists/users -d '{"input": {"followingOf": 1}, "search": "bo"}'
```

Ctrl-C stops the server. The data is gone with it.
