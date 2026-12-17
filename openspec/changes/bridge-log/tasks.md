# Tasks

## 1. Logger

- [x] 1.1 Add `log.rs`: file with 0600, size cap with one rotated file, levels from `AGENTS_BRIDGE_LOG`, RFC 3339 timestamps, quoting, text digest; verify unit tests for format, level filter, rotation, mode and digest

## 2. Events

- [x] 2.1 Log serve start and stop with the launcher (passed through `serve --detach`), sessions, `hello`, registrations, requests and daemon-to-client requests; verify an integration test that finds the `hello` line and no token or text
- [x] 2.2 Log the editor round trip: call case, open, claim and release, press with path, timer, expiry, delivery; verify by hand with a Ctrl-G flow in a temp state dir

## 3. Documentation

- [x] 3.1 Replace "Optional log" in SPEC 4.2 with a Logging subsection and add a README paragraph; verify `openspec validate bridge-log --strict`
