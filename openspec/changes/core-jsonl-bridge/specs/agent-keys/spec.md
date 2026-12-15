# Spec Delta

## Purpose

Defines how a running coding agent is named on the wire, and how a plugin's `session:` key becomes an alias of a host key.

## ADDED Requirements

### Requirement: Key grammar
An agent key SHALL be `<host>:<id>[@<scope>]` or `session:<id>`. `host` matches `[a-z][a-z0-9-]{0,31}`. `id` is non-empty and contains no `@`. An empty scope after `@` SHALL equal no scope. `session:` keys take no scope: everything after `session:` is the id.

#### Scenario: Scoped host key
- **WHEN** a request names agent `app:t1@/tmp/hc.sock`
- **THEN** it is accepted, with host `app`, id `t1` and scope `/tmp/hc.sock`

#### Scenario: Empty scope
- **WHEN** requests name `herdr:p1@` and `herdr:p1`
- **THEN** both address the same agent

#### Scenario: Session key keeps everything
- **WHEN** a request names `session:abc@def`
- **THEN** the key is a session key with id `abc@def`

### Requirement: Malformed keys
A request whose `agent` is not a well-formed key SHALL fail with `bad_request`.

#### Scenario: Bad host
- **WHEN** a request names agent `Herdr:1`
- **THEN** it fails with `bad_request`

#### Scenario: Empty id
- **WHEN** a request names agent `app:`
- **THEN** it fails with `bad_request`

### Requirement: Entries created on first use
Any request that takes an `agent` SHALL create that agent's entry on first use.

#### Scenario: Unknown agent read
- **WHEN** `draft.get` names an agent never seen before
- **THEN** it returns `text ""` and `rev 0`

### Requirement: Linking a session key
When a plugin registers with both `session` and `agent`, the session key SHALL become an alias of the host key. Everything addressed to the alias acts on the host key's entry. If a `session:` entry existed, its draft and history are merged into the host key's, its "editor seen" flag carries over, and the session entry is removed.

#### Scenario: Alias shares a draft
- **WHEN** `session:s1` is linked to `app:t1` and a client calls `draft.put` on `session:s1`
- **THEN** `draft.get` on `app:t1` returns that text

#### Scenario: Pre-existing session draft
- **WHEN** `session:s1` holds draft "hello" and the host key has none, then the two are linked
- **THEN** `app:t1` holds "hello", and `session:s1` has no entry of its own

### Requirement: Events carry the canonical key
Every event SHALL carry the canonical key, even when the change was made or subscribed through an alias.

#### Scenario: Write through alias
- **WHEN** a client subscribed to `session:s1` (an alias of `app:t1`) and another client writes through `session:s1`
- **THEN** the subscriber receives `draft.changed` with `agent` `app:t1`
