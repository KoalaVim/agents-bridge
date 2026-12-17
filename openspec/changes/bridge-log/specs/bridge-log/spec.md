# Spec Delta

## Purpose

Defines `bridge.log`, the server's debug log in the state dir.

## ADDED Requirements

### Requirement: Log file and rotation
The server SHALL append to `<state dir>/bridge.log`, created `0600` on unix. When the file reaches about 1 MiB it SHALL be renamed to `bridge.log.1`, replacing any older one, and a new file SHALL start.

#### Scenario: Rotation
- **WHEN** the log passes the size cap
- **THEN** `bridge.log.1` holds the old lines, `bridge.log` is small, and no `bridge.log.2` exists

### Requirement: Line format and level
Each event SHALL be one line: an RFC 3339 UTC timestamp with milliseconds, the level, the event name and `key=value` fields. A value with whitespace, quotes or `=` SHALL be double-quoted and escaped. `AGENTS_BRIDGE_LOG` SHALL select `off`, `error`, `info` or `debug`, default `info`; `off` SHALL create no file.

#### Scenario: Info hides debug
- **WHEN** the level is `info` and a request succeeds
- **THEN** no line is written for it, while a failed request writes a `req.failed` line with its error code

### Requirement: Secrets are never logged
The log SHALL NOT contain the token or any draft text. A text SHALL be logged only as its length and a short hash.

#### Scenario: Draft put
- **WHEN** a client puts the text `top secret` at debug level
- **THEN** the log has a `draft.changed` line with `len` and `hash` and does not contain `top secret`

### Requirement: Server and session events
At `info` the server SHALL log start (pid, port, version, launcher pid and command line), stop (reason), session open and close, `hello` (role, name), plugin and driver registrations, and failed requests.

#### Scenario: Detached start names the launcher
- **WHEN** a client runs `agents-bridge serve --detach`
- **THEN** `serve.start` names that client's pid and command line, not the short-lived detach process


### Requirement: Round-trip and daemon request events
At `info` the server SHALL log daemon-to-client requests (sent, answered, timed out) and the editor round trip: `editor.call` with its SPEC 10.3 case, `editor.open`, claim and release, key press request and return with the path used, timer start, expiry, and delivery with the time since the press.

#### Scenario: Late editor call
- **WHEN** a deliver round trip expires and the agent calls the editor command 11 s later
- **THEN** the log shows `roundtrip.expired`, then `editor.call` with case `3-nothing-pending` and `since_expiry_ms` near 9000

### Requirement: Debug events
At `debug` the server SHALL also log every request (op, agent, duration, result) and every draft change.

#### Scenario: Request at debug
- **WHEN** the level is `debug` and a client sends `draft.get`
- **THEN** a `req` line with `op=draft.get` and its duration is written
