# Tasks

## 1. Protocol and validation

- [x] 1.1 Add `KeyItem` / `NamedKey` with parsing and validation in `agent_ops` (64 items, 1000-character text with no control characters, `gap_ms` 0–1000 defaulting to 50, the closed key set). Verify with unit tests for every refusal in the spec's validation requirement, and that nothing is pressed on a refusal.
- [x] 1.2 Set `PROTOCOL_MINOR` to 1. Verify that the hello tests show `{major: 1, minor: 1}` for both transports, and that a 1.0 client is still accepted.

## 2. Lane and routing

- [x] 2.1 Add the `Keys` lane job in `exchange.rs`, and dispatch `agent.keys` in `ops.rs` through `driver_for` (no editor-seen condition; `no_driver` when there is none). Verify with tests:
  - two concurrent sequences are pressed one after the other;
  - a sequence queued behind a pending deliver starts after it ends;
  - `no_driver` for a `herdr:` key with no client driver.
- [x] 2.2 Add the client driver request `driver.keys` with the timeout `10 s + n × gap`, mapping `bad_request`, `unsupported` and unknown op to `unsupported`. Verify with a test client driver that answers `{}`, one that only knows `driver.press`, and one that never answers.
- [x] 2.3 Stop on the first failed item with `unavailable {pressed}`, and log `agent.keys` without content. Verify with tests: a driver failing on item 3 of 4 gives `{pressed: 2}`, and the log of a sequence typing `my secret` doesn't contain it.

## 3. Built-in herdr-app driver

- [x] 3.1 Add `press_items` with the D2 name mapping: `send_key` for keys, `send_text` for text, a per-item fallback to `hc keys` (`esc` for Escape, ASCII text as single-character arguments with `space`), `unsupported` for non-ASCII text in the fallback, and `gap_ms` sleeps. Verify with the stub-CLI tests in `herdr_app.rs` that the exact argv is used for each case and that the fallback happens per item.
- [x] 3.2 Document `agent.keys`, `driver.keys`, the vocabulary, errors, lanes, version 1.1 and the herdr-app mapping. Put them in SPEC.md (8.4 if needed, 8.5, 8.8, 9 with a short note that callers must check the screen, 11.1, 12) and the README's ops list. Verify with `openspec validate driver-keys --strict`, and that SPEC's op tables list both new names.
- [x] 3.3 Live check in an isolated herdr-app (own `HERDR_APP_HOME`, `HC_SESSION` and scratch `AGENTS_BRIDGE_DIR`; never the person's own window or core), with a Claude Code agent in default permission mode. Using `agent.keys` through a scratch client, confirm:
  - a permission prompt answered with its digit runs the command;
  - a plan rejected with `3`, the feedback text and `enter` stays in plan mode with the feedback;
  - an AskUserQuestion "Other" answer typed with a `text` item arrives intact, which checks the paste.

  Record the results and any change to the text path in design D4.

## Workflow follow-up

- KoalaVim's client driver: answer `driver.keys` for `herdr:` and `nvim:` agents (separate change in KoalaVim).
- Release and install (`make install`) before the viewer's `mobile-viewer` group 4 live check of plan and permission answers.
- Archive this change after review.
