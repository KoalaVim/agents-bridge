# Tasks

## 1. Spec amendments

- [x] 1.1 Amend SPEC.md with the agreed fixes, and verify each by reading the edited sections:
  - 6.5: ids keep increasing through a merge;
  - renumber 6.7 to 6.6;
  - 7.3: a stream may open before `hello`, and a pending POST keeps the session alive;
  - 8.5 and 8.8: the newest plugin registration wins;
  - 9.5 and 10.4: Enter only after the editor-call connection closes;
  - 10.1: the 2 s timer starts when the press returns;
  - 10.3: `opened` only with a fill path;
  - 12: update the constants table.

## 2. Scaffolding

- [x] 2.1 Create the Cargo package (lib + bin `agents-bridge`) with the module skeleton from design.md and the chosen dependencies; verify `cargo build` and `cargo clippy -- -D warnings` pass
- [ ] 2.2 Add a CI workflow that runs `cargo test` on macOS and Linux; verify it runs green on a push

## 3. Domain logic (pure)

- [x] 3.1 Implement `keys.rs` (grammar, empty scope, `session:` rule, formatting); verify unit tests cover every scenario in `specs/agent-keys`
- [x] 3.2 Implement `drafts.rs`: put rules, bridge writes, history cap/dedupe/blank, restore, increasing ids; verify unit tests for each `specs/drafts` scenario except persistence
- [x] 3.3 Implement the merge on linking with id preservation; verify unit tests for both merge scenarios and the ids-after-merge scenario

## 4. Persistence and server lifecycle

- [x] 4.1 Implement `paths.rs` (state dir resolution, 0700/0600); verify tests with `AGENTS_BRIDGE_DIR` set, empty and unset
- [x] 4.2 Implement `persist.rs` (load, skip invalid, 7-day prune, debounced atomic writer, final flush); verify tests for flush within 1 s, corrupt file, stale entry, and an unwritable dir not failing the op
- [x] 4.3 Implement `lock.rs` and `discovery.rs` (token, write after bind, pid-guarded removal); verify an integration test that a second `serve` exits 0 and the first's `bridge.json` is unchanged
- [x] 4.4 Implement `server.rs`: bind to 127.0.0.1:0, first-byte sniff, 5 s first-byte timeout, close on HTTP; verify integration tests for garbage byte, silent client and leading whitespace
- [x] 4.5 Implement idle exit (10 min, configurable in tests) and the shutdown sequence on signals; verify tests that an idle server exits, a connected client keeps it up, and SIGTERM removes `bridge.json`
- [x] 4.6 Implement `serve --detach`, `status` and `stop`; verify by script: detach returns within 3 s, `status` exits 0/1 correctly, and `stop` removes `bridge.json`

## 5. Protocol over JSON lines

- [x] 5.1 Implement `proto.rs` message types and `jsonl.rs` framing (blank lines, not-JSON reply, 4 MiB limit); verify integration tests for each `specs/transport` JSON-lines scenario
- [x] 5.2 Implement `hello` (constant-time token, version, role, name) and the before-hello rule; verify tests for wrong token, other major, unknown role and op-before-hello
- [x] 5.3 Implement the session outbox, concurrent request handling, and daemon-to-client requests with a 10 s timeout and error-code passthrough; verify tests for out-of-order replies, plugin timeout and code passthrough
- [x] 5.4 Implement `draft.get`, `draft.put`, `history.list` and `history.restore`, with `by` on events; verify tests for the conflict, idempotent write and restore scenarios over the wire
- [x] 5.5 Implement subscriptions, claims (`editor.claim`/`release`, `editor.released`), session-close cleanup and `shutdown`; verify tests for subscribe-all, claim takeover and release-without-claim

## 6. Agent operations (plugin path)

- [x] 6.1 Implement `plugin.register` (linking, op filtering, newest wins, pending fail on replace) and ops-change `draft.changed`; verify tests for neither-key, unknown-op, plugin-restart and plugin-leaves
- [x] 6.2 Implement adapter choice, `agent.ops`, and `ops` in `draft.get` and events; verify tests for the ops-map scenarios
- [x] 6.3 Implement `agent.read`, `agent.fill`, `agent.submit` and `agent.steer` on the plugin path; verify tests for read-replaces, not-applied, blank draft, successful steer and plugin-refuses
- [x] 6.4 Write `README.md` covering the protocol quick start for a plugin client (connect, hello, register, subscribe); verify the documented example session runs against a local server

## 7. Integration

- [ ] 7.1 Add an end-to-end test with a fake plugin and a `ui` client (aliasing, events carrying the canonical key, submit clearing the draft, a restart keeping drafts); verify it passes on macOS and Linux CI

## Workflow follow-up

- Archive this change before applying `editor-path`, `http-transport` and `windows-support`. They add requirements to the capabilities created here.
