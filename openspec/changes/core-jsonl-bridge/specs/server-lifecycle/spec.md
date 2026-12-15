# Spec Delta

## Purpose

Defines how the agents-bridge server process starts, is found by clients, stays single-instance, stores its state, and exits.

## ADDED Requirements

### Requirement: State dir location
The bridge SHALL use as its state dir the first match of: `$AGENTS_BRIDGE_DIR` if set and non-empty; on Linux `$XDG_STATE_HOME/agents-bridge`, defaulting to `~/.local/state/agents-bridge`; on macOS `~/Library/Application Support/agents-bridge`.

#### Scenario: Override by environment
- **WHEN** `AGENTS_BRIDGE_DIR=/tmp/x` is set and `serve` starts
- **THEN** `bridge.json`, `bridge.lock` and `drafts.json` are created under `/tmp/x`

#### Scenario: Empty override is ignored
- **WHEN** `AGENTS_BRIDGE_DIR` is set to an empty string on macOS
- **THEN** the state dir is `~/Library/Application Support/agents-bridge`

### Requirement: State dir permissions
On unix the bridge SHALL create the state dir with mode `0700` and every file it writes there with mode `0600`.

#### Scenario: Fresh state dir
- **WHEN** `serve` starts and the state dir does not exist
- **THEN** the dir is created with mode `0700`, and `bridge.json` and `drafts.json` have mode `0600`

### Requirement: Single instance
`serve` SHALL take an exclusive OS lock on `bridge.lock` before binding, and hold it for its whole life. If the lock is already held, `serve` SHALL exit 0 without binding or writing anything.

#### Scenario: Second serve
- **WHEN** a server is running and a second `agents-bridge serve` is started
- **THEN** the second process exits 0, and the first keeps serving with its `bridge.json` unchanged

#### Scenario: Concurrent starts
- **WHEN** two `serve` processes start at the same moment
- **THEN** exactly one binds and writes `bridge.json`, and both exit codes are 0

### Requirement: Discovery file
After the listener is bound, the server SHALL write `bridge.json` atomically (temp file then rename) with `pid`, `port`, `token`, `version`, `protocol {major, minor}`, and `editor` when the `agents-bridge-gedit` entry point exists next to the binary.

#### Scenario: Contents after start
- **WHEN** the server has started
- **THEN** `bridge.json` holds the server's pid, the bound port, a 43-character base64url token, and `protocol` `{"major":1,"minor":0}`

#### Scenario: Not written before bind
- **WHEN** binding the listener fails
- **THEN** no `bridge.json` is written

### Requirement: Per-start token
The token SHALL be 32 bytes from the OS RNG, encoded as base64url without padding, and SHALL be regenerated on every start.

#### Scenario: Restart changes token
- **WHEN** the server is stopped and started again
- **THEN** the new `bridge.json` holds a different token

### Requirement: Discovery file removal
On clean exit the server SHALL remove `bridge.json` only if it still holds this server's pid.

#### Scenario: File taken over
- **WHEN** `bridge.json` was replaced by another server's file and this server exits
- **THEN** the other server's file is left in place

### Requirement: Detached start
`serve --detach` SHALL start the server in the background, detached from the terminal, and return once `bridge.json` is written or after 3 s, whichever comes first.

#### Scenario: Detach returns
- **WHEN** `agents-bridge serve --detach` runs and no server is running
- **THEN** the command returns within 3 s, and the server keeps running after the launching terminal closes

### Requirement: Status command
`agents-bridge status` SHALL print the discovery info and whether the server answers a `hello`. It SHALL exit 0 if the server answers and 1 if it does not.

#### Scenario: No server
- **WHEN** no server is running and `status` runs
- **THEN** it reports that the server is not running and exits 1

#### Scenario: Server up
- **WHEN** a server is running and `status` runs
- **THEN** it prints the pid, port and version and exits 0

### Requirement: Stop command
`agents-bridge stop` SHALL ask the running server to exit by sending the `shutdown` op.

#### Scenario: Stop a running server
- **WHEN** a server is running and `stop` runs
- **THEN** the server exits, `bridge.json` is removed and the lock is released

### Requirement: Shutdown sequence
On idle exit, the `shutdown` op, SIGINT, SIGTERM or SIGHUP, the server SHALL close all sessions (failing their pending daemon requests with `unavailable`), write pending drafts, release the lock and remove `bridge.json`.

#### Scenario: Signal
- **WHEN** the server receives SIGTERM while a client is connected
- **THEN** the client's connection closes, `drafts.json` is current, and `bridge.json` is removed

### Requirement: Idle exit
Every request SHALL reset an idle timer. While any session is open the server SHALL stay up. With no sessions and no requests for 10 minutes the server SHALL exit through the shutdown sequence.

#### Scenario: Idle server exits
- **WHEN** the last session closed 10 minutes ago and no request arrived since
- **THEN** the server shuts down

#### Scenario: Long-lived client keeps it up
- **WHEN** one JSON-lines session stays connected for an hour without sending anything
- **THEN** the server is still running

### Requirement: Restart safety
Drafts and history SHALL survive a restart. Sessions, plugin and driver registrations, claims, subscriptions and pending round trips SHALL NOT survive.

#### Scenario: Restart
- **WHEN** a draft is written, the server is stopped and started again
- **THEN** `draft.get` returns the same text and rev, and no claims or registrations exist
