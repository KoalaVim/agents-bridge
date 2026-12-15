# Proposal

## Why

Some clients can only speak HTTP: for example, a viewer backend built on a fetch-only runtime, or a sandboxed plugin host. Phase 1 closes HTTP connections. This phase serves the same protocol over two HTTP routes on the same port. A web page in a browser must never be able to drive an agent, so the routes are guarded against DNS rebinding and cross-origin calls.

## What Changes

- `GET /v1/stream?client=<id>`: an NDJSON stream of events and daemon-to-client requests. It lasts 50 s; a new stream replaces the old one, and messages are queued while no stream is open.
- `POST /v1/rpc?client=<id>`: one message per body. A `req` gets its `res` as the body, and a `res` gets `{"ok":true}`. 400 for bad JSON, 413 for a body over 4 MiB.
- Access control on every request:
  - `Authorization: Bearer <token>` (otherwise 401);
  - `Host` must be `127.0.0.1:<port>` or `localhost:<port>` (otherwise 403);
  - any `Origin` header gets 403;
  - no `Access-Control-*` headers are ever sent.
- HTTP session lifecycle, as agreed in exploration:
  - a client id is a session, and a stream may open before `hello` and creates the session, but nothing is delivered on it until `hello` succeeds;
  - the session ends 10 s after the later of: its last stream closed, its last POST was answered;
  - a POST still waiting for its reply keeps the session alive.
- **BREAKING** (against phase 1 behaviour only): connections whose first byte is a letter are now served as HTTP instead of closed.

## Capabilities

### New Capabilities
- `http-transport`: the HTTP routes, the client-id session lifecycle, queuing, and the HTTP access-control rules.

### Modified Capabilities
- `transport`: removes the "HTTP not yet served" requirement. Letter-first connections are now handed to `http-transport`.

## Impact

- New modules: `http.rs` (request parsing, routes, auth) and `http_session.rs` (client-id registry, stream attach, linger timer, queue).
- Dependency: `hyper` 1.x (server, http1) with a prefixed-IO wrapper for the sniffed byte, or `httparse`. See design.md.
- Depends on `core-jsonl-bridge` being archived. It is independent of `editor-path`.
