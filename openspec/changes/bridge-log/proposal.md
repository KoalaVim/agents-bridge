# Proposal

## Why

The bridge logs nothing, so two live problems were hard to trace: which client restarted a stopped bridge, and a Ctrl-G delivery whose 2 s round-trip timer expired because the agent reacted about 11 s later. A timestamped log in the state dir shows both.

## What Changes

- The server appends to `<state dir>/bridge.log` (`0600`), one line per event: RFC 3339 UTC time with milliseconds, level, event name, `key=value` fields. At about 1 MiB it rotates to `bridge.log.1` (one kept).
- `AGENTS_BRIDGE_LOG=off|error|info|debug` sets the level (default `info`).
- Events: start and stop (reason, launcher pid and command line, passed through `serve --detach` by environment), sessions, `hello`, registrations, failed requests (all requests at debug), daemon-to-client requests, and every editor round-trip step (call, open, release, press, timer, expiry, delivery).
- Tokens and draft texts are never logged; a text appears as its length and a short hash.
- SPEC 4.2 `bridge.log` goes from "Optional log" to a Logging subsection; README gets a paragraph.

## Capabilities

### New Capabilities
- `bridge-log`: the log file, its format, rotation, level and what it records.

### Modified Capabilities
<!-- None. -->

## Impact

- New module `log.rs`; log calls in server, sessions, ops, exchange and drivers. `Bridge::request_shutdown` takes a reason, and the driver press returns the path it used.
- No protocol change and no new dependency.
