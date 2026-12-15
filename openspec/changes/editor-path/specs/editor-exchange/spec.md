# Spec Delta

## Purpose

Defines the server side of the editor round trip: how read and deliver jobs queue per agent, how `editor.call` is answered, and how read, fill and submit use the editor path when no plugin handles them.

## ADDED Requirements

### Requirement: One pending round trip per agent
Each canonical agent SHALL have at most one pending round trip. Later round trips SHALL wait in a FIFO queue and become pending, in order, when the one before them ends.

#### Scenario: Two deliveries in a row
- **WHEN** two `agent.fill` calls for the same agent are made back to back
- **THEN** the first editor call receives the first text, and the next editor call receives the second

### Requirement: Key press on becoming pending
When a round trip becomes pending, the bridge SHALL have the agent's driver press `editor`.

#### Scenario: Press on enqueue
- **WHEN** `agent.fill` is called for an editor-path agent with an idle lane
- **THEN** the agent's driver receives `driver.press {agent, key: "editor"}`

### Requirement: Round trip timeout starts after the press
A pending round trip's 2 s timeout SHALL start when the press attempt finishes, whether it succeeded or failed. A slow press SHALL NOT use up the round trip's time.

#### Scenario: Slow driver
- **WHEN** the driver takes 3 s to answer the press, and the editor call arrives 1 s after that
- **THEN** the round trip succeeds

#### Scenario: Failed press
- **WHEN** the press fails and no editor call arrives within 2 s after the failure
- **THEN** the round trip expires

### Requirement: Expiry
On timeout the job SHALL fail with `expired` and the next queued job SHALL start. For a deliver job, the undelivered text SHALL go to history with reason `expired`, and `expired {text}` SHALL be emitted to the agent's subscribers.

#### Scenario: Expired delivery
- **WHEN** a fill is enqueued and no editor call arrives in time
- **THEN** the fill fails with `expired`, the text is in history as `expired`, and subscribers get `expired {text}`

### Requirement: Editor seen
The first `editor.call` from an agent SHALL mark it "editor seen". After the answer is sent, `draft.changed` with the new `ops` SHALL be emitted. The flag SHALL carry over when a session key is linked.

#### Scenario: First call changes ops
- **WHEN** an agent with a reachable driver calls the editor command for the first time
- **THEN** subscribers get `draft.changed` whose `ops` show `"editor"` for read, fill and submit

### Requirement: Deliver answer
When a deliver job is pending, `editor.call {agent, file}` SHALL take it off the lane before any await, and answer `{"write": text}`. If the file is readable, non-blank and different from the delivered text, its content SHALL go to history as `fill`.

#### Scenario: Fill over a different box
- **WHEN** the agent's prompt file holds "draft A" and a delivery of "draft B" is answered
- **THEN** history holds "draft A" with reason `fill`, and the answer is `{"write": "draft B"}`

#### Scenario: Concurrent calls
- **WHEN** two editor calls for the same agent arrive at once while one deliver job is pending
- **THEN** exactly one of them receives `write`

### Requirement: Delivery confirmed on close
A delivery SHALL be confirmed when the editor command's session closes after receiving `write`, or 2 s after the answer if it has not closed by then. On confirmation, `delivered {}` SHALL be emitted to subscribers, the job SHALL succeed, and the next job SHALL start.

#### Scenario: Normal delivery
- **WHEN** the editor command receives `write`, writes the file and exits
- **THEN** `delivered` is emitted after its connection closes, not before

### Requirement: Read answer
When a read job is pending, `editor.call` SHALL take it and read the file. If the read fails, the job SHALL fail with `unavailable` and the answer SHALL be `fallback`. Otherwise the file text SHALL become the draft (a bridge write), the job SHALL succeed, and the answer SHALL be `{"read": true}`.

#### Scenario: Read the box
- **WHEN** `agent.read` is pending and the prompt file holds "hi"
- **THEN** the draft becomes "hi", `agent.read` returns it, and the editor command leaves the file unchanged

### Requirement: Opened answer
When nothing is pending, `editor.call` SHALL answer `{"opened": true}` only if a claimant or `editor`-role subscriber exists **and** the agent has a fill path (`ops.fill` is not null) **and** the file can be read. Then the file text becomes the draft and `editor.open {text, rev}` goes to the claimant if any, else to the `editor`-role subscribers. In every other case the answer SHALL be `fallback`.

#### Scenario: Claimed with a driver
- **WHEN** a person presses Ctrl-G, Neovim holds the claim, and a driver reaches the agent
- **THEN** only Neovim receives `editor.open`, and the editor command exits 0 without changing the file

#### Scenario: Claimed but no fill path
- **WHEN** a person presses Ctrl-G on an `nvim:` agent that has a claimant but no driver and no plugin fill
- **THEN** the answer is `fallback`

#### Scenario: Nobody listening
- **WHEN** a person presses Ctrl-G and no claimant or `editor` subscriber exists
- **THEN** the answer is `fallback`

### Requirement: Editor-path adapter choice
For read, fill and submit, when no plugin declares the op, the bridge SHALL use the editor path if the agent is "editor seen" and a driver can reach it, reporting `"editor"` in `ops`. If the agent is "editor seen" but no driver reaches it, the op SHALL fail with `no_driver`. Steer SHALL have no editor path.

#### Scenario: No driver
- **WHEN** `agent.fill` is called for an editor-seen `herdr:` agent with no client driver
- **THEN** it fails with `no_driver`

#### Scenario: Steer
- **WHEN** `agent.steer` is called for an editor-path-only agent
- **THEN** it fails with `unsupported`

### Requirement: Editor-path read and fill
`agent.read` SHALL enqueue a read job and return the resulting draft. `agent.fill` SHALL enqueue a deliver job of the given text (or the current draft) and return `{}` once the delivery is confirmed, without changing the draft. Expiry SHALL fail either one with `expired`.

#### Scenario: Fill does not change draft
- **WHEN** the draft is "a" and `agent.fill {text: "b"}` succeeds on the editor path
- **THEN** the draft is still "a"

### Requirement: Editor-path submit
`agent.submit` on the editor path SHALL deliver the text as a fill, wait 150 ms after the delivery is confirmed, then press `enter`. A driver failure SHALL keep its code. On success the draft SHALL become `""` with a bumped revision. On any failure it SHALL be unchanged.

#### Scenario: Enter after the write
- **WHEN** `agent.submit` runs on the editor path
- **THEN** the `enter` press is sent at least 150 ms after the editor command's connection has closed

#### Scenario: Enter fails
- **WHEN** the delivery succeeds but the `enter` press fails with `unavailable`
- **THEN** the submit fails with `unavailable`, and the draft is unchanged
