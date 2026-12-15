# Proposal

## Why

`SPEC.md` describes `agents-bridge`, a standalone Rust program that holds one draft prompt per coding agent and shares it among clients. Nothing is built yet. This first phase delivers the core every later phase builds on: the server process, the agent and draft model, the protocol, and the JSON-lines transport. Plugin-backed agents (the Claude mod) work end to end once it lands. It also folds the spec fixes agreed during exploration back into `SPEC.md`, so the document and the OpenSpec specs agree.

## What Changes

- New Rust crate producing the `agents-bridge` binary, with modes `serve [--detach]`, `status` and `stop` on macOS and Linux (Windows comes in `windows-support`).
- State dir, `bridge.lock` single-instance lock, `bridge.json` discovery file with a per-start token, idle exit, clean shutdown.
- Agent keys: parsing, canonical keys, `session:` aliases and linking with draft merge.
- Drafts: revisions, `draft.put` conflict rules, bridge writes, history (cap 20), `history.restore`, `drafts.json` persistence and 7-day pruning.
- Loopback TCP listener with first-byte protocol selection. JSON lines only in this phase: an HTTP first byte is closed until `http-transport` lands.
- Protocol: `hello` (token, version, role), requests, replies, events, subscriptions, claims, daemon-to-client requests, session teardown.
- Agent operations on the plugin path: `plugin.register`, `agent.ops`, `agent.read`, `agent.fill`, `agent.submit` and `agent.steer`. The newest plugin registration for an agent wins.
- `SPEC.md` amendments, all agreed in exploration:
  - the round trip timer starts when the key press returns (10.1);
  - Enter is pressed only after the editor command has written the file and closed its connection (9.5, 10.4);
  - `opened` is answered only when the agent has a fill path (10.3);
  - the HTTP session lifecycle (7.3);
  - the newest plugin registration wins;
  - history ids never decrease through a merge (6.5);
  - section 6.6 numbering is fixed.

## Capabilities

### New Capabilities
- `server-lifecycle`: state dir, files, discovery, single instance, detach, status, stop, idle exit, shutdown and restart behaviour.
- `agent-keys`: agent key grammar, canonical keys, `session:` aliases and linking.
- `drafts`: per-agent draft and revision rules, bridge writes, history, merge on linking, persistence.
- `transport`: loopback listener, first-byte protocol selection, JSON-lines framing, token check.
- `protocol`: message shapes, `hello`, roles, error codes, client ops, events, subscriptions, claims, daemon-to-client requests, session close.
- `agent-ops`: adapter choice, the `ops` map, and read, fill, submit and steer on the plugin path.

### Modified Capabilities
<!-- None: no specs exist yet. -->

## Impact

- New: `Cargo.toml` and `src/`, a single binary crate with a library target for tests.
- Dependencies: `tokio`, `serde` and `serde_json`, a file-lock crate, an OS RNG, `base64`, a constant-time compare.
- `SPEC.md` is edited (amendments above).
- Clients (the Claude mod, KoalaVim, the viewer) can be ported against this phase. Editor-path agents need `editor-path`, and HTTP-only clients need `http-transport`.
