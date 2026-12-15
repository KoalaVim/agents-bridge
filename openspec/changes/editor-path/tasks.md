# Tasks

## 1. Drivers

- [x] 1.1 Implement the `Driver` trait and client drivers (`driver.register` set replacement, alias matching, newest wins, removal on close, ops-changed events); verify integration tests for replace-set, register-by-alias, client-overrides-built-in and Neovim-quits
- [x] 1.2 Implement `driver.press` dispatch with the 10 s timeout and error-code passthrough; verify a test where a driver error keeps its code
- [x] 1.3 Implement the herdr-app driver (`PATH` then bundle lookup, cached; `herdr-app do terminal.send_key` then `hc keys`; scope via `HC_TERMINAL_SOCKET`; 5 s timeout; argv only); verify tests that use stub `herdr-app`/`hc` scripts on a temp `PATH`, for fallback-to-hc, scope env and hanging CLI

## 2. Exchange

- [x] 2.1 Implement per-agent lanes with generation-guarded pending jobs, a press on promotion, the timer armed after the press attempt, and expiry (history `expired`, `expired` event, next job); verify unit and integration tests for the slow-driver, failed-press and expired-delivery scenarios
- [x] 2.2 Implement the `editor.call` op: editor seen plus the first-call ops event, deliver (take before await, `fill` history), read, and opened (claim/subscriber routing, fill-path check) or fallback; verify tests for each `specs/editor-exchange` answer scenario, including concurrent calls
- [x] 2.3 Implement delivery confirmation on editor-call session close, with the 2 s guard and the `delivered` event; verify a test that `delivered` arrives only after the client closes
- [x] 2.4 Extend adapter choice with the editor path (`"editor"` in `ops`, `no_driver`, no steer); implement editor-path read, fill and submit (Enter 150 ms after confirmation, draft cleared only on full success); verify tests for no-driver, steer-unsupported, fill-keeps-draft, enter-after-write timing and enter-fails

## 3. Editor command

- [x] 3.1 Implement mode selection (`editor` subcommand, `gedit` in the file name via `current_exe`/`argv[0]`, last argument as the file); verify tests that run the binary through a hardlink and pass `+12 file`
- [x] 3.2 Implement caller-key derivation and the sync client (absolute path, `bridge.json`, 500 ms connect, pipelined hello + `editor.call`, 10 s wait, write then fsync then close); verify tests for no-key, no-server (fallback under 600 ms, no server spawned), hung server and write-then-close
- [x] 3.3 Implement the unix fallback chain (`AGENTS_BRIDGE_FALLBACK_EDITOR`, `VISUAL`, `EDITOR`, `vi`; self-skip; `sh -c` with `"$@"`; 127/spawn = not found; signal = 128; final error message); verify tests that use stub editors for self-skip, arguments, missing editor and nothing-runs
- [x] 3.4 Add the `editor` field to `bridge.json` when `agents-bridge-gedit` sits next to the binary, and an install script or `cargo xtask install` that creates the hardlink; verify that after install `bridge.json` names the entry point

## 4. Documentation and integration

- [x] 4.1 Document `$EDITOR` setup for Claude Code and Codex, and the client-driver protocol for Neovim, in `README.md`; verify the documented commands work on a local install
- [x] 4.2 Add an end-to-end test with a fake agent (a script that runs `$EDITOR` on a temp file when the stub driver presses `editor`): fill, read, submit and two deliveries in a row; verify it passes on macOS and Linux CI
- [x] 4.3 Manually check with Claude Code in herdr-app: Ctrl-G with Neovim claiming opens there, and `agent.submit` from a UI client sends the prompt; record the result in the PR description

## Verification notes

- 4.3 checked on 2026-12-15 on macOS, in an isolated herdr-app window (its own `HC_SESSION`, app home and bridge state dir), against Claude Code v2.1.347:
  - a manual Ctrl-G made the agent editor-seen, with ops `read`/`fill`/`submit` = `editor`;
  - `agent.fill` showed the text in the prompt box, and `agent.read` captured it back;
  - with an `editor` client holding the claim, a manual Ctrl-G sent `editor.open` to the claimant only and left the box unchanged;
  - `agent.submit` cleared the draft in 0.19 s, and Claude replied to the submitted prompt.

## Workflow follow-up

- Archive after `core-jsonl-bridge` is archived, so the new capabilities sit alongside the core specs.
