# Proposal

## Why

Live tests showed Codex runs the editor command up to about 11-19 s after a deliver Ctrl-G on its first press after starting (later presses take about 1.2 s). With a 2 s round-trip timer the deliver expires, and the late `editor.call` is treated as a person-pressed Ctrl-G (SPEC 10.3 case 3), which replaces the draft with the box's old text. Separately, session ids restart at `s1` on every bridge start, so logs from two bridge lifetimes cannot be told apart.

## What Changes

- The round-trip timeout goes from 2 s to 15 s. `AGENTS_BRIDGE_ROUND_TRIP_MS` sets it in milliseconds (the existing `AGENTS_BRIDGE_TEST_ROUND_TRIP_MS` still overrides it, for tests).
- Session ids become `s<pid>-<n>` instead of `s<n>`.
- SPEC 8.2, 10.1, 12 and the README are updated.

## Capabilities

### New Capabilities
- `editor-round-trip`: the round-trip timeout and its setting; the session id format.

### Modified Capabilities
<!-- None. -->

## Impact

- `config.rs`, `state.rs`. No protocol change. A client that parsed `s<n>` from `hello` would break; none in this repo or the viewer does.
- A deliver whose agent never answers now holds its lane for 15 s instead of 2 s before the next queued job starts.
