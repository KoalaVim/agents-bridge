# Spec Delta

## Purpose

Defines how a client reads, fills, submits or steers an agent's real prompt box: which adapter is used, how the `ops` map reports it, and the plugin-path behaviour of each operation.

## ADDED Requirements

### Requirement: Plugin registration
`plugin.register {agent?, session?, ops}` SHALL register the session as the agent's plugin, link `session` to `agent` when both are given, and return `{agent}` with the canonical key. At least one of `agent` or `session` is required. `ops` SHALL be filtered to `read`, `fill`, `submit` and `steer`; unknown ops are dropped.

#### Scenario: Neither key
- **WHEN** a plugin registers with only `ops`
- **THEN** it receives `bad_request`

#### Scenario: Unknown op dropped
- **WHEN** a plugin registers `ops ["read","teleport"]`
- **THEN** `agent.ops` reports `read: "plugin"`, and the remaining ops come from other adapters or are `null`

### Requirement: Newest plugin wins
When a second session registers as plugin for an agent that already has one, the newer registration SHALL replace the older one. Requests pending on the replaced plugin SHALL fail with `unavailable`. Subscribers SHALL receive `draft.changed` with the new `ops`.

#### Scenario: Plugin restarts
- **WHEN** plugin session P1 is registered for `app:t1` and P2 registers for `app:t1` while P1 is still connected
- **THEN** `agent.read` on `app:t1` is sent to P2, not P1

### Requirement: Adapter choice
For read, fill, submit and steer, the bridge SHALL use the plugin path when the agent's registered plugin declares the op. Otherwise it SHALL use the next available adapter. If none applies, the op SHALL fail with `unsupported`, unless a later capability defines a more specific code.

#### Scenario: No plugin, no other adapter
- **WHEN** `agent.steer` is called for an agent with no plugin
- **THEN** it fails with `unsupported`

### Requirement: Ops map
`agent.ops {agent}` SHALL return `{agent, ops}`. `ops` maps each of `read`, `fill`, `submit` and `steer` to the adapter that would handle it (`"plugin"`, or another adapter's name), or to `null`. `draft.get` and `draft.changed` SHALL carry the same `ops`.

#### Scenario: Plugin with read and submit
- **WHEN** a plugin registered `ops ["read","submit"]` and no other adapter reaches the agent
- **THEN** `ops` is `{read: "plugin", fill: null, submit: "plugin", steer: null}`

### Requirement: Read via plugin
`agent.read` on the plugin path SHALL send `read {agent}`. If the reply has a string `text`, it SHALL become the draft (a bridge write) and the result SHALL be the resulting `{text, rev}`. A reply without a string `text` SHALL fail with `unavailable`.

#### Scenario: Read replaces draft
- **WHEN** the draft is "a" and the plugin's read returns `{text: "b", cursor: 1}`
- **THEN** the result has text "b", and "a" is in history as `replaced`

### Requirement: Fill via plugin
`agent.fill {agent, text?}` on the plugin path SHALL send `fill {agent, text}`, using the current draft when `text` is absent. It SHALL return `{}` on `applied: true` and fail with `not_applied` (`data {reason}`) on `applied: false`. The draft SHALL NOT change.

#### Scenario: Not applied
- **WHEN** the plugin answers `fill` with `{applied: false, reason: "busy"}`
- **THEN** the op fails with `not_applied` and `data {reason: "busy"}`

### Requirement: Submit and steer via plugin
`agent.submit` and `agent.steer` SHALL use the given text, or the current draft when none is given. A blank text SHALL fail with `bad_request`. On `applied: true` the draft SHALL become `""` with a bumped revision, and the result is `{text: "", rev}`. On any failure the draft SHALL be unchanged.

#### Scenario: Blank draft
- **WHEN** the draft is "  " and `agent.submit` is called without text
- **THEN** it fails with `bad_request`

#### Scenario: Successful steer
- **WHEN** the draft is `{text "go", rev 2}` and the plugin applies `steer`
- **THEN** the result is `{text: "", rev: 3}`, and subscribers get `draft.changed`

#### Scenario: Plugin refuses
- **WHEN** the plugin answers `submit` with `applied: false`
- **THEN** the op fails with `not_applied`, and the draft is unchanged
