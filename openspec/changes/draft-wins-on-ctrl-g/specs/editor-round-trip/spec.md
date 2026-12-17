# Spec Delta

## Purpose

Defines which text opens when a person presses the editor key with nothing pending.

## ADDED Requirements

### Requirement: Draft wins if newer
On an `editor.call` with nothing pending, the bridge SHALL keep the draft and send `editor.open` with the draft text when the draft's revision is above the agent's `box_rev`, the draft is not blank and the box text differs from it. The box text SHALL be added to history as `replaced`; the draft's text and revision SHALL NOT change. Otherwise the box text SHALL become the draft as before.

#### Scenario: Page edit after the box was synced
- **WHEN** the draft was edited by a client after the box was last synced and the person presses the editor key
- **THEN** `editor.open` carries the draft text and the box text is in history as `replaced`

#### Scenario: Box synced
- **WHEN** the box was synced at the draft's current revision and holds different text
- **THEN** the box text becomes the draft and is opened

#### Scenario: Equal texts
- **WHEN** the box text equals the draft
- **THEN** nothing changes and the draft is opened

### Requirement: Box sync tracking
The bridge SHALL set `box_rev` to the draft's revision after a captured read, a plugin read, a confirmed delivery, an applied plugin fill, submit or steer, and a case 3 call where the box won.

#### Scenario: Confirmed delivery
- **WHEN** a delivery is confirmed
- **THEN** a later press with different box text and an unchanged draft lets the box win
