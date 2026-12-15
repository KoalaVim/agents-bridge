# Design

## Context

The listener already sniffs the first byte and closes letter-first connections (`core-jsonl-bridge`). Sessions are transport-independent: each has an outbox `mpsc` and a pending-request map. This phase adds a second way to attach to a session.

## Goals / Non-Goals

**Goals:**
- HTTP clients see exactly what JSON-lines clients see (shared session and outbox).
- The access checks run before any session state is touched.

**Non-Goals:**
- HTTP/2, TLS, keep-alive tuning, compression.
- Any browser support: browsers are refused by design.

## Decisions

### hyper with a prefixed IO
Use `hyper` 1.x `server::conn::http1` over a `Rewind<TcpStream>` that replays the sniffed bytes first. This gives correct HTTP/1.1 parsing, chunked streaming bodies and keep-alive without hand-rolling them.
- *Alternative:* hand-rolled `httparse` with `Connection: close` streams. It is fewer dependencies, but it means owning chunked encoding, header limits and edge cases. Rejected unless binary size becomes a concern.

### Session attach model
An `HttpSession` wraps the core `Session` with:
- `stream: Option<StreamHandle>` (an `mpsc::Sender<Bytes>` to the current response body, plus a cancel token);
- `queue: VecDeque<Outgoing>`;
- `inflight_posts: usize`;
- a linger deadline.

A pump task drains the session outbox. When a stream is attached and the session is past `hello`, it writes to the stream. Otherwise it pushes to the queue. Attaching a stream cancels the previous one, then flushes the queue. The 50 s lifetime is a `sleep` racing the body.

### Lifecycle timer
On every stream close and every POST completion, if `inflight_posts == 0` and no stream is attached, the linger deadline is set to now + 10 s. A single task checks the deadline and closes the session through the same path as a JSON-lines EOF, so claims, registrations and pending requests are cleaned up identically.

### Check order
Origin (403), Host (403), token (401), path (404), client id (400), then route handling. Origin and Host checks come first, so a browser never learns whether a token is valid.

## Risks / Trade-offs

- [An unbounded queue for a client that never reconnects] → The session ends 10 s after its last activity, and the queue is dropped with it.
- [A daemon request sent while no stream is open waits in the queue and may hit its 10 s timeout] → Same timeout semantics as JSON lines. Documented: HTTP clients should keep a stream open.
- [hyper adds compile time and binary size] → Accepted. It is revisited in `windows-support` if size matters for packaging.

## Implementation decisions (apply phase)

### Crates and IO
- `hyper` 1.x (`server`, `http1`), `hyper-util` (`tokio`, for `TokioIo`), `http-body` 1, `http-body-util` 0.1 and `bytes` 1.
- `http::Prefixed<TcpStream>` implements `AsyncRead`/`AsyncWrite`. It replays the bytes read while sniffing, then reads from the socket.
- `server::handle_conn` passes the stream, the sniffed bytes and the listener port to `http::serve`. `serve` runs `http1::Builder::new().serve_connection(...)` and races it against `bridge.shutdown`. On shutdown it calls `graceful_shutdown()`, so an in-flight response (for example the reply to the `shutdown` op) is still written.

### Checks
- Order: Origin present (403), then Host not `127.0.0.1:<port>` or `localhost:<port>` (403, `localhost` matched case-insensitively), then Bearer token (401, `subtle::ConstantTimeEq`), then route (404), then client id (400). No session state is touched before the client-id check passes.
- A route is a method plus a path: `GET /v1/stream` and `POST /v1/rpc`. Any other pair, including `OPTIONS /v1/rpc`, gets 404 (SPEC 7.3: "Any other path returns 404"). There is no 405.
- Error responses are `text/plain` with a one-line reason. No response sets any `Access-Control-*` header.
- Every request that passes the checks calls `bridge.activity.touch()`.

### `HttpSession` (src/http_session.rs)
- `Bridge.http: http_session::Registry` maps a client id to `Arc<HttpSession>`. The first GET or POST for an unknown id creates one: a core `Session` with a fresh `next_session_id()`, plus a pump task and a lifecycle task.
- `HttpSession { client, sid, inner: Mutex<Inner>, wake: Notify }` and `Inner { ready, stream: Option<StreamHandle { gen, tx: mpsc::UnboundedSender<Bytes> }>, queue: VecDeque<Bytes>, inflight: usize, deadline: Option<Instant>, closed }`.
- The pump drains the core outbox. Each message is serialized as one NDJSON line. If `ready` is set and a stream is attached, the line goes to the stream. Otherwise it goes to `queue`. All of this happens under `inner`, so ordering against attach and flush is total.
- Attaching a stream replaces `stream`. Dropping the old sender ends the old body after it yields what it already buffered. If `ready` is set, the queue is flushed into the new stream.
- A `hello` POST that succeeds sets `ready` and flushes the queue. A stream that opens before `hello` therefore gets 200 with headers and no lines until `hello` succeeds.
- The stream body (`StreamBody`) holds the receiver, a `sleep(stream_lifetime)` and a detach guard. When the lifetime fires, it detaches (sets `stream = None` if `gen` is still current, so new messages queue). It then closes the receiver, yields what was already buffered, and ends. If the body is dropped early (the client went away) and `gen` is still current, any un-yielded lines are put back at the front of the queue.
- An HTTP-side `hello` does not need `args.token`, because the Bearer header has already authenticated the request. If `args.token` is missing, the server fills in the bridge token before calling `ops::hello`. If it is present and wrong, the result is `unauthorized`, as over JSON lines. A `hello` error with `close` closes the HTTP session after the reply is produced.

### Lifecycle
- The session is active while `stream.is_some() || inflight > 0`. A POST increments `inflight` once the checks pass, and an RAII guard decrements it when the handler returns or is dropped. On every transition to inactive (stream detached or dropped, POST answered), `deadline = now + linger`. The lifecycle task wakes on `wake` and on the deadline. When the session is inactive and the deadline has passed, it closes the session.
- Closing an `HttpSession`: remove it from the registry (only if the same `Arc`), set `closed`, drop the stream sender, then call `Bridge::close_session(&bridge, &sid)`, never `State::close_session`. The core session's outbox sender drops with it, so the pump ends. On bridge shutdown, the lifecycle task closes the session at once.
- After a session closes, a request for the same client id creates a new session, which must post `hello` again.
- Constants: `Config.stream_lifetime` (50 s, `AGENTS_BRIDGE_TEST_STREAM_MS`) and `Config.http_linger` (10 s, `AGENTS_BRIDGE_TEST_LINGER_MS`).

### POST handling
- The body is read with a 4 MiB limit: a `Content-Length` over the limit, or `http_body_util::Limited` overflowing, gets 413. Non-JSON gets 400. JSON that is not a valid message (`parse_incoming` fails) gets 200 with an error `res`, the same as over JSON lines.
- `res` goes to `bridge.on_reply(sid, id, result)` and is answered `{"ok":true}`. `evt` is also answered `{"ok":true}`. For a `req` other than `hello`, `ops::dispatch` is called synchronously when the request arrives, and the handler then awaits the future and returns `Outgoing::res(id, result)` as the body. Replies to client requests never go through the outbox. A non-`hello` request before `hello` gets a `bad_request` res. A successful `shutdown` op calls `request_shutdown()` once its reply has been built. Graceful connection shutdown makes sure that reply is still written.

### `editor-call` sessions over HTTP
A delivery that waits on an `editor-call` session to close would otherwise wait for the 10 s linger, or fall back to the 2 s confirmation guard. So when a session whose role is `editor-call` answers `editor.call`, the HTTP session is closed through the shared close path as soon as hyper drops that response body, which means it was fully written or the connection went away. A later POST from the same client id starts a fresh session. The real editor command still uses JSON lines, so only hand-written HTTP clients are affected.

### 413 drain (found during apply)
On an oversized body, the server reads and discards the rest of the body before it answers 413. It stops after 32 MiB or 2 s, whichever comes first. Without this, hyper closes a socket that still has unread data, the client gets a connection reset, and it never sees the 413.

### `watch` guard in `select!` (found during apply)
The lifecycle task waits on shutdown with `async { shutdown.wait_for(..).await.ok(); }`, so the `watch` read guard is dropped before the arm runs. If the guard is still held, `close` can deadlock when it reaches `Bridge::close_session`, because a pending `request_shutdown` write is queued behind that read guard.
