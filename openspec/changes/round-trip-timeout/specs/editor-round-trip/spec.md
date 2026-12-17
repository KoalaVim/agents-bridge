# Spec Delta

## Purpose

Defines the editor round-trip timeout and the session id format.

## ADDED Requirements

### Requirement: Round-trip timeout
The bridge SHALL expire a pending editor round trip 15 s after its press attempt returns. `AGENTS_BRIDGE_ROUND_TRIP_MS`, read at server start, SHALL set the timeout in milliseconds; a missing, non-numeric or zero value SHALL leave the default.

#### Scenario: Late editor call
- **WHEN** the agent runs the editor command 12 s after a deliver press
- **THEN** the call is answered `write` and the delivery succeeds

#### Scenario: Setting
- **WHEN** the server starts with `AGENTS_BRIDGE_ROUND_TRIP_MS=500`
- **THEN** an unanswered deliver fails with `expired` after about 500 ms

### Requirement: Session ids are unique across restarts
A session id SHALL be `s<pid>-<n>`, with the server's process id and a counter that starts at 1 in each run.

#### Scenario: Restart
- **WHEN** the server is restarted and a client says hello
- **THEN** its session id differs from every id of the earlier run
