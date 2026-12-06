# Plan: OURO-34, serve with app scope, startup/shutdown and the HTTP server

**Goal:** `serve(APP, port=)` creates the Router's app-scoped dependencies once, including ones that lend, serves HTTP/1.1 from `ouro_rt` one request at a time, and on Ctrl-C finishes the current request and cleans up in reverse with `Outcome.Ok`.
The "app-scoped needs request-scoped" check already exists in `deps/resolve.rs` (OURO-32/33). This ticket keeps it and adds a fixture showing it also covers app-scoped dependencies that lend.

## Decisions

1. `serve(router: Router, port: int) -> None` is a stub in `web.ouro`. The compiler writes its body, as it does for `handle`: a `match` on `_site` that calls `crate::__web::serve_<N>`.
2. `serve_<N>` creates every app-scoped dependency in site N's plans, in order of first appearance (already dependency order). A lender becomes a nested closure, as in `web_dependencies`. The innermost closure stores each value in the dependency's `OnceCell` and calls `ouro_rt::server::serve`, so cleanup runs in reverse when the server returns.
3. The server is a new `runtime/src/server.rs`. `serve(port, loc, handler)` binds and installs the Ctrl-C handler, then calls `serve_on(listener, &Limits, &AtomicBool, handler)`, which tests can drive directly. The handler takes method, path, headers and body and returns `(status, body)`. Generated code turns that into a `Request` and calls `handle`.
4. JC: binds to 127.0.0.1. `port=0` picks a free port. Prints `listening on http://127.0.0.1:<port>` and flushes. A port that can't be bound traps at the `serve` call.
5. JC limits: headers 16 KiB (431); bodies 1 MiB checked against `Content-Length` before reading (413); read/write timeouts 10 s, read timeout answers 408 if possible; any `Transfer-Encoding` gets 411; malformed request line or header gets 400; server-made responses have empty bodies.
6. JC: query string removed before routing. Header names passed as sent. Responses carry `Content-Length` and `Connection: close`, plus `Content-Type: application/json` when there is a body.
7. JC: if an app-scoped dependency raises at startup, lenders already created are cleaned up with `Outcome.Failed`, then `ouro_rt::trap` reports it at the dependency's declaration (exit 101), before anything listens.
8. JC Ctrl-C: `extern "C" fn signal` for SIGINT under `#[cfg(unix)]`; handler sets an `AtomicBool` and resets SIGINT to default (second Ctrl-C kills). `accept` is non-blocking, polled every 50 ms. After shutdown `serve` returns to `main` normally.
9. JC: app-scoped `lends` is now allowed. A non-lending app-scoped dependency can still be created lazily through `handle` without `serve`. A lending one traps when reached that way: "the app-scoped `x` lends, so only `serve` can create it".
10. JC: `orm.database` stays non-lending.

## Steps

1. **HTTP server.** `runtime/src/server.rs` (`Limits`, `serve_on`, parsing, status reasons, response writing), `pub mod server` in `runtime/src/lib.rs`, tests in `runtime/src/server_tests.rs` (200 passthrough, query stripped, chunked 411, 413, 431, 400, slow-client timeout, stop flag). Check: `just test-runtime server`.
2. **Ctrl-C and entry point.** In `server.rs`: `#[cfg(unix)]` `signal`, SIGINT handler, public `serve(port, loc, handler)` (decisions 4, 8). Unit test raising SIGINT in-process. Check: `just test-runtime server`.
3. **Allow app-scoped `lends`.** Remove the error from `constructs/deps/check.rs`; flip `app_scope_cannot_lend` in `constructs/deps/tests.rs`; in `dependency_decl` (`deps/codegen.rs`) add `pub(crate) fn set_<name>` and make a lender's accessor trap when empty (decision 9); replace `tests/fixtures/deps/fail/app_scope_lends.*` with `tests/fixtures/deps/trap/app_lends_without_serve.*`. Check: `just test-construct deps`.
4. **Generate `serve`.** Stub + docstring in `library/web.ouro`; dispatch next to `handle` in `pipeline/codegen/mod.rs`; new `constructs/web/serve.rs` with `web_serve` and `emit_serve_sites` called from `emit_web` (decisions 1, 2, 7). No `Router(...)` call → site 0. Check: `just compile`, `just test-construct web`.
5. **Fixtures.** `deps/trap/serve_startup_raises`, `deps/fail/app_lender_needs_request`, `deps/fail/serve_bad_args`. Check: `just test-construct deps`.
6. **End-to-end test.** `compiler/tests/serve.rs` + `just test-serve` recipe (wired into `just test`): build a program with an app-scoped lender, run with `port=0`, POST an action, send a 413, `kill -INT`, check exit 0, cleanup line with `Ok`, setup ran once. Check: `just test-serve`.
7. **Language server and docs.** `SCOPE_DOC` in `constructs/deps/lsp.rs`; hover test for `serve` in `compiler/tests/lsp.rs`; update `docs/serve.md` status, `docs/decisions.md` Dependencies, `docs/architecture.md` serve lowering, a `docs/guide.md` section in a non-executed block, doc comments in `constructs/web/mod.rs` and `constructs/deps/mod.rs`; append JCs 4–10 to `docs/judgment-calls.md`. Parser, formatter, grammar unchanged (`serve` is an ordinary call). Check: `just test-lsp`, `just test-guide`.
8. **Full run.** `just ci`.

## Out of scope

- Creating missing tables at startup in development (needs a dev/prod mode).
- `orm.database` lending and disconnecting at shutdown.
- Keep-alive, chunked bodies, TLS, HTTP/2, concurrent requests.
- Different providers for the same app-scoped type across groups of one site.
- `TestClient`, middleware, CORS, static files, login.
