# Proposal

## Why

A prompt editor that opens beside an agent, such as KoalaVim's `kv --edit-prompt`, needs to know where to
split: which side of the agent and how big. Each editor client picks this today (KoalaVim reads its own
`ai.mux.editor_size`), so every editor places its pane differently and the setting lives in a different
place for each one. The bridge is the one thing every editor client already reads, so it should own the
layout of the prompt editor pane and publish it.

## What Changes

- An optional settings file, `config.json`, in the bridge's state dir (next to `bridge.json`). Its
  `editor_pane` object sets `direction` (`"right"` or `"down"`) and `size` (the editor's share of the
  agent's pane, a number between 0 and 1, exclusive).
- The server reads `config.json` when it starts. A missing file means the defaults: `right`, `0.5`. A file
  that is unreadable, not valid JSON or holds out-of-range values is logged as a warning, and the server
  starts with the defaults for the bad fields.
- `bridge.json` gains an `editor_pane` field, `{ "direction": ..., "size": ... }`, holding the values in
  effect. Editor clients read it to split the pane. The field is additive: old clients ignore it.
- `agents-bridge config` prints the settings in effect and the file they came from, for checking a setup.
- The bridge does not split panes itself in this change: the editor client does, through its host (herdr
  or herdr-app), with these values.

## Capabilities

### New Capabilities
- `editor-pane`: the prompt editor pane's layout settings: where they are set, their defaults and
  validation, and how the bridge publishes them to editor clients.

### Modified Capabilities
<!-- None: the main specs are not yet synced; bridge.json's new field is specified in the new capability. -->

## Impact

- `src/config.rs` (new settings loader), `src/discovery.rs` (`editor_pane` in `Discovery`),
  `src/server.rs` (load on start, warn), `src/main.rs` (`config` subcommand).
- `SPEC.md` 4.2 (files: `config.json`), 4.3 (`bridge.json`'s `editor_pane`), a new section for the
  settings.
- `README.md`: how to set the pane layout.
- No new dependencies (`serde_json` is already used). No protocol version change.
- Consumer: KoalaVim's `edit-prompt-mode` change reads `bridge.json`'s `editor_pane`.
