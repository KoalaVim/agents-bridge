# Design

## Context

This is a greenfield Rust crate. The behavioural contract is `SPEC.md` (amended in this change) and the specs in this change. Prior art is the TypeScript bridge in `claude-markdown-viewer-prompt-bridge/src/daemon/prompt/` (drafts, agents, exchange, drivers, server, about 1,300 lines). Its modules and tests are a useful map, but it is not wire-compatible (SPEC.md Appendix A). This phase targets macOS and Linux. Windows is the `windows-support` change.

## Goals / Non-Goals

**Goals:**
- A core that later phases extend by adding modules, without restructuring. The editor path, drivers and HTTP each plug into the same session and state layers.
- Pure, synchronous domain logic (keys, drafts, history, merge) that can be unit tested with no I/O.
- Integration tests that drive a real server over TCP, using a temp `AGENTS_BRIDGE_DIR`.

**Non-Goals:**
- The editor path, the editor command, drivers (`editor-path` change).
- HTTP (`http-transport` change).
- Windows specifics (`windows-support` change).

## Decisions

### Crate layout
One package with a `lib` (all logic) and a thin `main.rs` (argument dispatch). Modules:

```
src/
  main.rs          argv -> mode (serve | status | stop; later: editor)
  paths.rs         state dir resolution + permissions
  discovery.rs     bridge.json read/write/remove, token
  lock.rs          bridge.lock
  keys.rs          AgentKey parse/format, canonicalisation
  drafts.rs        Draft, History, put/bridge_write/merge (pure)
  persist.rs       drafts.json load/prune + debounced writer task
  state.rs         Bridge state: agents, aliases, sessions, plugins, claims, subs
  session.rs       Session (outbox sender, pending daemon requests, role, name)
  proto.rs         serde message types, error codes
  ops.rs           client op dispatch
  agent_ops.rs     adapter choice + plugin path
  server.rs        listener, first-byte sniff, idle timer, shutdown
  jsonl.rs         JSON-lines framing over a split TcpStream
```

### Concurrency: one `std::sync::Mutex<State>`, never held across `.await`
All shared state lives in one struct behind a blocking mutex. Ops take the lock, mutate, collect the events to send, release, and then do their I/O. Waiting on a plugin reply uses a `oneshot` registered in the session's pending map while the lock is held, then awaited after the lock is released. Every check-then-act therefore happens in one critical section. That gives SPEC.md 10.3's "take the job off the lane before any await" rule structurally.
- *Alternative:* an actor task owning state, driven over mpsc. It is cleaner under heavy contention, but at this scale it adds a message enum per op and makes replies more indirect. It is rejected for now; the module boundaries allow switching later.

### Sessions are transport-independent
`Session` owns an unbounded `mpsc::Sender<Outgoing>` and a pending-request map. The JSON-lines writer task drains the channel to the socket. The HTTP transport (later) drains the same channel into a stream or a queue. This is how "JSON-lines and HTTP sessions receive identical events" holds by construction.

### Runtime and crates
`tokio` (multi-thread), `serde`/`serde_json`, `fs4` for the lock, `getrandom` + `base64` for the token, `subtle` for constant-time comparison, `nix` or `libc` for `setsid`/umask on unix, `dirs` for home and XDG paths. `anyhow` is used only in `main`. Errors use a typed `BridgeError { code, message, data }`.

### Persistence
Drafts are written by a dedicated task. Every change marks the state dirty and notifies the task, which sleeps until 1 s after the first unflushed change, snapshots under the lock, and writes outside it (temp file, `fsync`, rename, mode 0600). Shutdown forces a final flush. `touched` updates on reads also mark the state dirty, and are covered by the same coalescing.

### History ids through a merge
Each agent keeps `hseq`, the last id it issued. On a merge, entries keep their ids. On a collision, the later-sorted entry gets a fresh id from `max(A.hseq, B.hseq) + 1` upward, and `hseq` becomes the max issued. This replaces SPEC.md 6.5's "renumbered from 1", which contradicted 6.4's "only increases".

### Detach on unix
`serve --detach` re-executes itself as `serve` with stdio redirected to `/dev/null` (or `bridge.log`) and calls `setsid` in the child (`pre_exec`). The parent polls `bridge.json` for a pid that differs from the previous one, for up to 3 s.

### SPEC.md amendments
Applied in this change, so all later phases implement the amended text:
- 6.5: history ids no longer renumbered.
- 6.6 numbering.
- 7.3: the HTTP stream may open before `hello`.
- 8.5 and 8.8: the newest plugin wins.
- 9.5 and 10.4: Enter after the editor command's connection closes.
- 10.1: the timer starts after the press.
- 10.3: `opened` requires a fill path.

## Risks / Trade-offs

- [The mutex becomes a hot spot] → Critical sections are short and synchronous. Profile only if a client floods `draft.put`.
- [The unbounded outbox grows for a slow client] → JSON-lines writers are local. Log when a session's backlog passes a threshold, and revisit if it happens.
- [The persisted `touched` timestamp is updated on every read] → coalesced into the 1 s flush, so reads at most trigger one write per second.
- [The ops map shape must allow future adapters] → `ops` values are strings, not an enum on the wire, so phase 2 adds `"editor"` without a protocol change.

## Migration Plan

Nothing to migrate: this is a new program. The old mdp bridge keeps running until clients are ported. The two use different state dirs and transports, so they coexist.
