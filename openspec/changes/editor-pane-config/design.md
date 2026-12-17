## Context

The bridge is configured today only through environment variables, and those are test knobs (`AGENTS_BRIDGE_TEST_*`) or per-process settings (`AGENTS_BRIDGE_DIR`, `AGENTS_BRIDGE_LOG`). A detached server inherits the environment of whichever client happened to start it, so an environment variable is a poor place for a lasting preference. `bridge.json` is the one file every client already reads (SPEC 4.3), and it already carries an install-level value, `editor`.

KoalaVim's new `kv --edit-prompt` opens a light Neovim in a pane split off the agent's. The person wants herdr's split, not KoalaVim's `ai.mux.editor_size`, to follow one bridge setting.

## Goals / Non-Goals

**Goals:**
- One place to set the prompt editor pane's direction and size, for every editor client.
- Clients learn the values from `bridge.json`, with no extra request.

**Non-Goals:**
- The bridge splitting panes or starting editors. The editor client does that through its host.
- Live reload of the settings.
- Other settings in `config.json`. The file is shaped to take more later.

## Decisions

- **`config.json` in the state dir, not TOML.** `serde_json` is already a dependency, and the state dir is already per-user and `0700`. TOML would add a crate for one object. The file is written by the person, so the server never rewrites it.
- **Read at start, published in `bridge.json`.** Clients already re-read `bridge.json` on reconnect (4.6), so publishing there needs no new op and no protocol version change. A new `config.get` op was considered and rejected: it adds a round trip to the editor's start path for a value that never changes while the server runs.
- **Bad values never stop the server.** The bridge is started by clients in the background (`serve --detach`), where an error at start is invisible. A warning in `bridge.log` and the default for that field keep the editor key working.
- **Defaults `right`, `0.5`.** These match herdr-app's `pane.split` default size and KoalaVim's current `editor_size` default, so nothing moves for people who set nothing.
- **`agents-bridge config`.** It prints what a server would use, so a person can check a file without restarting the server or reading `bridge.json`.

## Risks / Trade-offs

- [The setting changes only on restart] → `agents-bridge config` shows the values, and the README says to restart (`agents-bridge stop`, then any client restarts it).
- [A client reads an old `bridge.json` without `editor_pane`] → clients treat a missing field as the defaults.
