# Tasks

## 1. Build and CI

- [ ] 1.1 Add a `windows-latest` leg to CI, and fix compile errors behind `cfg(windows)` stubs; verify `cargo build` and `cargo test` run on Windows CI (failing tests are allowed to be marked until group 2)

## 2. Server on Windows

- [ ] 2.1 Implement the `%LOCALAPPDATA%` state dir and inherited access lists; verify the default-location test on Windows CI
- [ ] 2.2 Verify that `fs4` locking works for single instance; verify the second-serve test on Windows CI
- [ ] 2.3 Implement detach with creation flags and null stdio; verify a test that `serve --detach` returns within 3 s and the server outlives its parent
- [ ] 2.4 Implement the console control handler wired to shutdown (blocking on close until flushed); verify a test that sends Ctrl-Break to a child `serve` and checks that `bridge.json` is gone

## 3. Editor command and drivers on Windows

- [ ] 3.1 Accept `gedit` in the file name minus `.exe`; verify a test that copies the binary to `agents-bridge-gedit.exe` and runs it
- [ ] 3.2 Implement the `cmd /d /s /c` launch via `raw_arg`, the `notepad` default and 9009 as not-found; verify tests with stub `.cmd` editors, including a path with spaces and a missing editor
- [ ] 3.3 Implement `PATH`×`PATHEXT` lookup for `herdr-app`/`hc`; verify a test with a stub `herdr-app.cmd` on a temp `PATH`

## 4. Packaging, docs and conformance

- [ ] 4.1 Produce release zips per OS containing `agents-bridge` and `agents-bridge-gedit` (hardlink on unix, copy on Windows); verify by unpacking each and running `status`
- [ ] 4.2 Add Windows setup notes (setting `EDITOR` for Claude Code, `AGENTS_BRIDGE_FALLBACK_EDITOR`) to `README.md`; verify them by following the steps on a Windows machine
- [ ] 4.3 Add a conformance test suite mapping one test to each SPEC.md 13 checklist item; verify it passes on macOS, Linux and Windows CI
- [ ] 4.4 Manually check on Windows: Claude Code with `EDITOR` pointing at `agents-bridge-gedit.exe`, with and without a running server; record the result in the PR description

## Workflow follow-up

- Archive after `core-jsonl-bridge`, `editor-path` and `http-transport` are archived.
