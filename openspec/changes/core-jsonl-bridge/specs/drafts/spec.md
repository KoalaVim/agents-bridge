# Spec Delta

## Purpose

Defines the per-agent draft prompt: its revision rules, the writes the bridge makes on its own, its history, how drafts merge when keys link, and how they persist.

## ADDED Requirements

### Requirement: Draft state
Each canonical agent SHALL have `{text, rev, touched, history}`. `rev` starts at 0 and increases on every accepted change. `touched` SHALL be updated on every read or write of the draft.

#### Scenario: Fresh agent
- **WHEN** `draft.get` is called for a new agent
- **THEN** the result is `{agent, text: "", rev: 0, ops}`

### Requirement: Idempotent equal write
A `draft.put` whose `text` equals the current text SHALL succeed without a new revision and without an event, whatever `base` is.

#### Scenario: Equal text, stale base
- **WHEN** the draft is `{text "a", rev 3}` and a client puts `text "a"` with `base 1`
- **THEN** the result is `{text "a", rev 3}` and no `draft.changed` is emitted

### Requirement: Revision conflict
A `draft.put` with a `base` different from the current `rev`, without `force: true`, SHALL fail with `conflict`. Its `data` is the current `{text, rev}`, and the draft is unchanged.

#### Scenario: Stale base
- **WHEN** the draft is `{text "a", rev 3}` and a client puts `text "b"` with `base 2`
- **THEN** the reply is a `conflict` error with `data` `{text "a", rev 3}`

### Requirement: Accepted write
A non-conflicting `draft.put` SHALL set the text, increment `rev`, return `{text, rev}` and emit `draft.changed` to subscribers. With `force: true`, the replaced text SHALL go to history with reason `forced`.

#### Scenario: Forced write
- **WHEN** the draft is `{text "a", rev 3}` and a client puts `text "b"` with `base 0, force: true`
- **THEN** the draft is `{text "b", rev 4}` and history's newest entry is "a" with reason `forced`

### Requirement: Argument types
`draft.put` SHALL fail with `bad_request` unless `text` is a string and `base` is an integer.

#### Scenario: String base
- **WHEN** a client puts `base: "3"`
- **THEN** it fails with `bad_request`

### Requirement: Bridge writes
Writes made by the bridge itself SHALL skip the revision check. A plugin `read` result, an editor-path read and an `editor.open` capture SHALL set the text and record the old text as `replaced`. A successful submit or steer SHALL set `""`. `history.restore` SHALL record the old text as `restored`. Only submit and steer bump `rev` when the new text equals the old.

#### Scenario: Read with same text
- **WHEN** the draft is `{text "a", rev 3}` and a plugin read returns "a"
- **THEN** the draft stays `{text "a", rev 3}`

#### Scenario: Submit clears
- **WHEN** a submit succeeds with the draft `{text "a", rev 3}`
- **THEN** the draft becomes `{text "", rev 4}`

### Requirement: History rules
History SHALL be kept newest first, at most 20 entries per agent. Each entry is `{id, text, at, reason}`, with `at` in Unix milliseconds. Blank or whitespace-only texts SHALL never be added. Adding a text already present SHALL first remove the older entry.

#### Scenario: Cap
- **WHEN** 21 distinct texts are added to an agent's history
- **THEN** `history.list` returns 20 entries, and the oldest is gone

#### Scenario: Duplicate moves to front
- **WHEN** history holds "x" as its third entry and "x" is added again
- **THEN** "x" appears once, as the newest entry

#### Scenario: Blank ignored
- **WHEN** a forced write replaces the text "   "
- **THEN** no history entry is added

### Requirement: History ids never decrease
History entry ids SHALL be unique per agent and only increase over the agent's life, including across a merge on linking. A new entry's id SHALL be greater than every id the agent has ever issued.

#### Scenario: Ids after a merge
- **WHEN** a host key whose last issued id is 7 merges with a session record whose last issued id is 4
- **THEN** every merged entry keeps a unique id, and the next new entry gets an id greater than every id in the merged history

### Requirement: History restore
`history.restore {agent, id}` SHALL make the entry's text the draft (a bridge write with reason `restored`) and return `{text, rev}`. An unknown id SHALL fail with `bad_request`.

#### Scenario: Restore
- **WHEN** history holds entry 5 with text "old" and the client restores id 5
- **THEN** the draft text is "old", and the previous text is in history as `restored`

#### Scenario: Unknown id
- **WHEN** a client restores id 999 that does not exist
- **THEN** it fails with `bad_request`

### Requirement: Merge on linking
When a session record A is linked into a host record B that already exists, the kept text SHALL be B's if non-empty, else A's. `rev` SHALL be `max(A.rev, B.rev) + 1`. History SHALL be both histories plus the other text (reason `replaced`) when non-empty and different, sorted newest first and capped at 20. `draft.changed` SHALL be emitted for the host key. If B does not exist, A moves over unchanged.

#### Scenario: Both non-empty
- **WHEN** A is `{text "s", rev 2}` and B is `{text "h", rev 5}`, and they are linked
- **THEN** the host draft is `{text "h", rev 6}`, history includes "s" as `replaced`, and subscribers get `draft.changed`

#### Scenario: Host empty
- **WHEN** A is `{text "s", rev 2}` and B is `{text "", rev 1}`, and they are linked
- **THEN** the host draft is `{text "s", rev 3}`

### Requirement: Persistence
Drafts SHALL persist to `drafts.json` as `{"v":1,"agents":{<key>:{text,rev,touched,hseq,history}}}`, written atomically within 1 s of any change and again on shutdown. A failed write SHALL NOT fail any operation.

#### Scenario: Flush delay
- **WHEN** a client writes a draft
- **THEN** `drafts.json` contains it within 1 s

#### Scenario: Unwritable file
- **WHEN** the state dir becomes read-only and a client writes a draft
- **THEN** the `draft.put` succeeds

### Requirement: Loading and pruning
On start the bridge SHALL skip invalid entries, start empty if the file cannot be read, and drop entries untouched for 7 days.

#### Scenario: Corrupt file
- **WHEN** `drafts.json` holds invalid JSON and the server starts
- **THEN** the server starts with no drafts

#### Scenario: Stale entry
- **WHEN** an entry's `touched` is 8 days old at start
- **THEN** that agent reads as `{text "", rev 0}`
