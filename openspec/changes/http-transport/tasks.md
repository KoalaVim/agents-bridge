# Tasks

## 1. HTTP plumbing

- [x] 1.1 Add `hyper` and a `Rewind` IO wrapper; hand letter-first connections to `http1::Builder`; verify a test that `GET /x` now returns 404 instead of a closed connection
- [x] 1.2 Implement the check order (Origin 403, Host 403, Bearer 401 in constant time, 404, client-id 400) and make sure no response carries `Access-Control-*`; verify tests for DNS rebinding, browser fetch, missing token (no session created), bad client id, unknown path and OPTIONS preflight

## 2. HTTP sessions

- [x] 2.1 Implement the `HttpSession` registry keyed by client id, wrapping the core session, with a stream-before-hello hold; verify the stream-before-hello test
- [x] 2.2 Implement `GET /v1/stream`: NDJSON body, replacement of an existing stream, a 50 s lifetime, queue flush on attach; verify tests for stream lifetime (with a shortened constant), replacement and event-during-reconnect
- [x] 2.3 Implement `POST /v1/rpc`: a `req` answered with its `res`, a `res` routed to the pending daemon request with `{"ok":true}`, 400/413; verify tests for request, oversized body and a plugin answering `read` over HTTP
- [x] 2.4 Implement the linger lifecycle (in-flight POST counter, 10 s after the later of stream close and POST answer, cleanup through the shared close path); verify tests for long-POST-keeps-session and linger-end

## 3. Documentation and integration

- [x] 3.1 Document the HTTP client flow (stream first, then hello over POST, reconnect loop) in `README.md`; verify the documented `curl` commands work against a local server
- [ ] 3.2 Add a side-by-side integration test of a JSON-lines and an HTTP subscriber receiving identical events; verify it passes on macOS and Linux CI

## Workflow follow-up

- Archive after `core-jsonl-bridge` is archived. The `transport` REMOVED delta needs the main `transport` spec to exist.
