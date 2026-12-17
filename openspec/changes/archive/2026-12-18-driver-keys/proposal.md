# Proposal

## Why

The markdown viewer is adding a way to answer Claude Code's dialogs (plan approval, permission prompts) from its page and from a phone, as part of its `mobile-viewer` change. Live spikes showed that those dialogs can be answered only by pressing keys in the agent's terminal:
- the digit of a permission choice, read from the screen;
- `2` to approve a plan with manual edits;
- `3`, then feedback text and Enter, to reject a plan.

The Claude mod knows which keys answer which dialog, but it can't press keys in its own terminal. Today the bridge only presses two abstract keys, `editor` and `enter`, and only for its own editor round trip.

## What Changes

- **A new client op: `agent.keys {agent, keys, gap_ms?}`.** It presses a short sequence in the agent's terminal through the agent's driver. Each item is either:
  - `{key}`, from a fixed set of abstract keys: arrows, `enter`, `tab`, `escape`, `space`, `backspace`, `0`–`9`;
  - `{text}`, literal text typed as the person would.

  Items are pressed in order with a small gap between them. A sequence runs alone in the agent's lane, so it never interleaves with an editor round trip.
- **A new daemon-to-driver request: `driver.keys {agent, keys, gap_ms}`** for client drivers. A driver that doesn't know it makes the op fail with `unsupported`.
- **The built-in herdr-app driver presses sequences:**
  - keys go through `terminal.send_key`, text through `terminal.send_text`;
  - the `hc keys` fallback is kept, with text pressed as single-character keys when it is plain ASCII.
- **The protocol minor version goes to 1.** `hello` reports `{major: 1, minor: 1}`, so clients can tell whether `agent.keys` exists before calling it. Nothing else changes for 1.0 clients.
- **`bridge.log`** records each sequence's agent, route, item count and outcome, and never its text.
- **SPEC.md** sections 8.5, 8.8, 9, 11 and 12 and the README are updated.

## Capabilities

### New Capabilities
- `agent-key-presses`: pressing a client-chosen sequence of keys and text in an agent's terminal through its driver: the op, its validation, ordering and serialization, routing to client and built-in drivers, errors, versioning and logging.

### Modified Capabilities
<!-- None: no existing capability spec changes; SPEC.md is updated as documentation. -->

## Impact

- **Code:**
  - `src/ops.rs`: dispatch of `agent.keys`;
  - `src/agent_ops.rs` and `src/exchange.rs`: the op, and serialization in the lane;
  - `src/drivers/mod.rs`, `client.rs` and `herdr_app.rs`: a sequence press;
  - `src/proto.rs` (or wherever `PROTOCOL_MINOR` lives): minor 1;
  - `src/log.rs`: fields.
- **Clients:**
  - the markdown viewer's Claude mod calls `agent.keys` when the bridge speaks 1.1 (its `mobile-viewer` change);
  - KoalaVim's client driver doesn't answer `driver.keys` yet, so `nvim:` and `herdr:` agents it drives get `unsupported` until it does. That is a follow-up in KoalaVim.
- **Security:** any authenticated client can already send text to an agent (`agent.submit`). Pressing keys widens that to dialog answers. The token and loopback rules are unchanged.
