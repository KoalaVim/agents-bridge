# Spec Delta

## Purpose

Defines the transport-independent message protocol: message shapes, the `hello` handshake, roles, error codes, client ops, events, subscriptions, claims, and requests the daemon sends to clients.

## ADDED Requirements

### Requirement: Message shapes
Messages SHALL be `req {t, id, op, args}`, `res {t, id, ok, result | error {code, message, data?}}` and `evt {t, ev, agent, data}`. Requests SHALL be able to flow both ways. Daemon-originated ids SHALL be strings `d1`, `d2`, … per session. Unknown fields SHALL be ignored.

#### Scenario: Missing op
- **WHEN** a client sends `{"t":"req","id":1,"args":{}}`
- **THEN** it receives a `bad_request` error for id 1

#### Scenario: Unknown field
- **WHEN** a client sends `draft.get` with an extra `foo` field in args
- **THEN** the request succeeds

### Requirement: Out-of-order replies
The server SHALL be allowed to reply to requests in any order. A slow op SHALL NOT block replies to later requests on the same session.

#### Scenario: Slow submit does not block
- **WHEN** a client sends `agent.submit`, which waits on a plugin, and then `draft.get`
- **THEN** the `draft.get` reply arrives before the submit reply

### Requirement: Hello handshake
The first message of a session SHALL be `hello {version, role, name?, token}`. The server SHALL check the token first (failure: `unauthorized`, then close). It SHALL then check the major version (failure: `version` with `data {"speaks":[1]}`, then close), then the role (failure: `bad_request`, session stays open). Success returns `{version, session}`.

#### Scenario: Other major
- **WHEN** a client says `hello` with `version {major: 2, minor: 0}` and a valid token
- **THEN** it receives a `version` error with `data {"speaks":[1]}`, and the connection closes

#### Scenario: Unknown role
- **WHEN** a client says `hello` with role `admin`
- **THEN** it receives `bad_request`, and it can send another `hello` on the same connection

#### Scenario: Op before hello
- **WHEN** a client sends `draft.get` before a successful `hello`
- **THEN** it receives `bad_request`

### Requirement: Display name
`hello.name` SHALL label the client in `by` fields and claim lists, and SHALL default to the session id.

#### Scenario: Name in by
- **WHEN** a client named `nvim` writes a draft
- **THEN** subscribers' `draft.changed` carries `by: "nvim"`

### Requirement: Roles
The roles `editor`, `plugin`, `driver`, `ui` and `editor-call` SHALL be accepted. Roles SHALL NOT restrict which ops a client may send. They affect only event routing.

#### Scenario: UI writes a draft
- **WHEN** a `ui`-role client calls `draft.put`
- **THEN** the write is processed like any other client's

### Requirement: Error codes
Errors SHALL use the codes `unauthorized`, `version`, `bad_request`, `conflict`, `unsupported`, `no_driver`, `not_applied`, `expired` and `unavailable`, with the meanings in SPEC.md 8.4. An unknown op SHALL fail with `bad_request`.

#### Scenario: Unknown op
- **WHEN** a client sends op `frobnicate`
- **THEN** it receives `bad_request`

### Requirement: Subscriptions
`subscribe {agent}` SHALL add that agent to the session's set, and `subscribe {}` SHALL subscribe to all agents. Both return `{claims}`, a map from canonical key to claimant name. `unsubscribe {agent}` SHALL remove one agent, and `unsubscribe {}` SHALL clear all.

#### Scenario: Subscribe all
- **WHEN** a client subscribes with `{}` and any agent's draft changes
- **THEN** the client receives that `draft.changed`

#### Scenario: Unsubscribe all
- **WHEN** a client that subscribed to two agents sends `unsubscribe {}`
- **THEN** it receives no further events

### Requirement: Draft events
`draft.changed {text, rev, ops, by?}` SHALL go to the agent's subscribers on every accepted change. It SHALL also be emitted with the current draft whenever the agent's `ops` may have changed (a plugin registers or leaves).

#### Scenario: Plugin leaves
- **WHEN** a plugin's session closes
- **THEN** subscribers of its agent get `draft.changed` with that agent's plugin ops reported as `null`

### Requirement: Claims
`editor.claim {agent}` SHALL make the session the agent's only claimant and return `{claims}`. A previous claimant SHALL receive `editor.released {}`. `editor.release {agent}` SHALL drop the session's claim and return `{released}`. A session's claims SHALL be dropped when it closes.

#### Scenario: Claim taken over
- **WHEN** session A holds the claim on `app:t1` and session B claims it
- **THEN** A receives `editor.released` for `app:t1`, and the claims map names B

#### Scenario: Release without claim
- **WHEN** a session that holds no claim releases `app:t1`
- **THEN** the result is `{released: false}`

### Requirement: Daemon-to-client requests
The server SHALL send requests to clients (`read`, `fill`, `submit`, `steer`, `driver.press`) and wait 10 s for a reply. A timeout SHALL fail with `unavailable`. An error reply SHALL keep its code, or become `unavailable` if it has none.

#### Scenario: Plugin silent
- **WHEN** the server sends `read` to a plugin that never answers
- **THEN** the originating op fails with `unavailable` after 10 s

#### Scenario: Plugin error code kept
- **WHEN** a plugin answers `fill` with error code `not_applied`
- **THEN** the originating op fails with `not_applied`

### Requirement: Session close
When a session closes, its pending daemon requests SHALL fail with `unavailable`, and its plugin and driver registrations and its claims SHALL be removed. Agent entries and aliases SHALL stay.

#### Scenario: Plugin disconnects mid-request
- **WHEN** an `agent.submit` is waiting on a plugin and the plugin's connection drops
- **THEN** the submit fails with `unavailable`, and the draft is unchanged

### Requirement: Shutdown op
`shutdown {}` SHALL reply `{}` and then shut the server down.

#### Scenario: Shutdown
- **WHEN** a client sends `shutdown`
- **THEN** it receives `{}`, and the server exits shortly after
