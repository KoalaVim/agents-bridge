# Spec Delta

## Purpose

Defines how the bridge presses keys in an agent's terminal: client drivers that register for agents, and the built-in herdr-app driver for `app:` keys.

## ADDED Requirements

### Requirement: Client driver registration
`driver.register {agents}` SHALL make the session the driver for those keys, replacing that session's previous set. A key SHALL match if it is the agent's canonical key or one of its aliases. Subscribers of affected agents SHALL receive `draft.changed` with the new `ops`.

#### Scenario: Replace set
- **WHEN** a driver registers `["nvim:1","nvim:2"]` and then `["nvim:2"]`
- **THEN** it no longer drives `nvim:1`

#### Scenario: Register by alias
- **WHEN** `session:s1` is linked to `herdr:p1` and a driver registers `["session:s1"]`
- **THEN** presses for `herdr:p1` go to that driver

### Requirement: Driver precedence
A client driver SHALL take precedence over the built-in driver. Among client drivers, the most recently registered matching one SHALL win.

#### Scenario: Client overrides built-in
- **WHEN** a client driver registers `app:t1`
- **THEN** presses for `app:t1` go to that client, not to herdr-app

### Requirement: Press request
Presses SHALL be sent as `driver.press {agent, key}`, with `key` being `"editor"` or `"enter"`, and the driver replies `{}`. The 10 s daemon-request timeout and error rules apply.

#### Scenario: Driver error
- **WHEN** a driver answers `driver.press` with error code `unavailable`
- **THEN** the press fails with `unavailable`

### Requirement: Driver leaves
When a driver's session closes, its registrations SHALL be removed, and subscribers of the affected agents SHALL receive `draft.changed` with the new `ops`.

#### Scenario: Neovim quits
- **WHEN** a Neovim session driving `nvim:1` closes
- **THEN** `ops` for `nvim:1` report `null` for the editor-path ops

### Requirement: Reachability
An agent SHALL be reachable by a driver if a client driver matches it, or if its host is `app` (built-in). Every other host SHALL be reachable only through a client driver.

#### Scenario: Herdr without a client driver
- **WHEN** no client driver matches `herdr:p1`
- **THEN** `herdr:p1` is not reachable

### Requirement: Built-in herdr-app driver
For `app:<id>[@<scope>]` the built-in driver SHALL run `herdr-app do terminal.send_key '{"terminal":"<id>","keys":"<k>"}'`, with `<k>` `ctrl-g` for `editor` and `enter` for `enter`. When the key has a scope it sets `HC_TERMINAL_SOCKET=<scope>`. If that fails, it SHALL run `hc keys <id> <k>` with `ctrl+g` or `enter`. If both fail, the press SHALL fail with `unavailable`.

#### Scenario: Fallback to hc
- **WHEN** `herdr-app` is not found and `hc` succeeds
- **THEN** the press succeeds

#### Scenario: Scope passed through the environment
- **WHEN** the agent key is `app:t1@/tmp/hc.sock`
- **THEN** the command runs with `HC_TERMINAL_SOCKET=/tmp/hc.sock`

### Requirement: Driver command safety
Driver commands SHALL be run with an argument vector, never through a shell, each with a 5 s timeout.

#### Scenario: Hanging CLI
- **WHEN** `herdr-app` hangs
- **THEN** it is killed after 5 s and `hc` is tried

### Requirement: CLI lookup
The bridge SHALL find `herdr-app` and `hc` on `PATH` first, then in the macOS bundle locations from SPEC.md 11.1. It SHALL cache each lookup for the life of the process.

#### Scenario: Bundle location
- **WHEN** `herdr-app` is not on `PATH` but `/Applications/Herdr.app/Contents/MacOS/Herdr` exists
- **THEN** that path is used
