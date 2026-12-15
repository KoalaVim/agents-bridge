# Proposal

## Why

Most coding agents (Claude Code, Codex and others) have no plugin, but they do support `$EDITOR` through Ctrl-G. Phase 1 (`core-jsonl-bridge`) can only reach agents through a plugin. This phase adds the editor path, so the bridge can read, fill and submit any `$EDITOR`-capable agent by pressing its editor key and swapping text through the prompt file. It also delivers the `agents-bridge-gedit` entry point, whose own invariant is that the editor key never hangs and never loses the prompt.

## What Changes

- Editor exchange in the server: one FIFO lane of round trips per agent. The 2 s timeout starts when the key press returns. Expired deliveries go to history and emit `expired`.
- `editor.call` op with the four answers `write`, `read`, `opened` and `fallback`:
  - `opened` is answered only when the agent has a fill path;
  - a `write` delivery is confirmed when the editor command's connection closes after writing.
- Editor-path adapter for read, fill and submit, used when no plugin declares the op, the agent has called the editor command, and a driver reaches it. Submit presses Enter 150 ms after the delivery is confirmed. `no_driver` is returned when no driver reaches the agent.
- `agents-bridge editor <file>` mode and the `agents-bridge-gedit` name-selected entry point:
  - derives the caller key from the environment;
  - 500 ms connect, 10 s answer wait;
  - never starts the server;
  - fallback editor chain through `sh` on unix.
- Drivers: `driver.register` and `driver.press` for client drivers (newest wins), and the built-in herdr-app driver (`herdr-app do terminal.send_key`, then `hc keys`) for `app:` keys.
- `editor.open` routing to the claimant or to `editor`-role subscribers. `delivered` and `expired` events.

## Capabilities

### New Capabilities
- `editor-exchange`: the server side of the editor round trip: lanes, timeouts, `editor.call` answers, editor-path adapter behaviour for read, fill and submit, and the `editor.open`, `delivered` and `expired` events.
- `editor-command`: the `agents-bridge editor` / `agents-bridge-gedit` client: key derivation, talking to the server, acting on answers, the fallback editor chain, and naming.
- `drivers`: how key presses reach an agent's terminal: client drivers and the built-in herdr-app driver.

### Modified Capabilities
<!-- None. The core capabilities from core-jsonl-bridge are extended through the new capabilities above; their adapter-choice rule already defers to "the next available adapter". -->

## Impact

- New modules: `exchange.rs`, `editor_cmd.rs`, `fallback.rs`, `drivers/{mod,client,herdr_app}.rs`, and the `editor` mode in `main.rs`.
- Packaging: install `agents-bridge-gedit` next to `agents-bridge` (a hardlink or symlink on unix). `bridge.json` gains `editor`.
- Users point `$EDITOR` (or the agent's editor setting) at `agents-bridge-gedit`.
- Depends on `core-jsonl-bridge` being archived first.
