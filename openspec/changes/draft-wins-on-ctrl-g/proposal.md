# Proposal

## Why

A person edits an agent's draft on the web page, then presses the editor key (Ctrl-G) in an agent whose prompt box still holds older text. With nothing pending (SPEC 10.3 case 3) the bridge replaced the draft with the box text and opened that, so the page edit vanished from the editor's view.

## What Changes

- Per agent, the bridge tracks `box_rev`, the draft revision at which the box was last known to be at least as new as the draft.
- On a person-pressed editor key, if the draft changed after that (and is non-blank and differs from the box), the draft wins: `editor.open` carries the draft text, and the box text goes to history as `replaced`. Otherwise the box wins as before.
- `bridge.log` `editor.open` gets `case=3-draft-newer` or `3-box-wins`.
- SPEC 10.3 gains 10.3.1.

## Capabilities

### New Capabilities
- `draft-wins-on-ctrl-g`: which text a person-pressed editor key opens.

### Modified Capabilities
<!-- None. -->

## Impact

- `state.rs`, `exchange.rs`, `agent_ops.rs`, `persist.rs`. No protocol change. After a bridge restart `box_rev` is unset, so a non-blank draft that differs from the box wins once; the box text is in history.
