# Design

## Context

See proposal.md for why. The bridge already has everything a sequence needs:

- **Driver choice:** `State::driver_for(canonical)` (`src/state.rs`) picks a client driver, the most recent first, else `DriverRoute::HerdrApp` for `app:` keys.
- **Pressing:** `drivers::press(bridge, canonical, route, PressKey)` presses one abstract key.
  - Client drivers get `driver.press`, through `call_client` with the 10 s reply timeout.
  - The built-in driver runs `herdr-app do terminal.send_key` and falls back to `hc keys`, with a 5 s timeout per command and an argv that is never passed through a shell (`src/drivers/herdr_app.rs`).
- **Per-agent lanes:** `src/exchange.rs` keeps a queue of editor jobs (read, deliver), one pending at a time. A deliver holds its lane until the round trip ends or expires (15 s).
- **herdr-app commands** (`herdr-app/src/commands.rs`):
  - `terminal.send_key {keys, terminal}` takes one key in keys.json syntax, such as `down`, `space` or `1`;
  - `terminal.send_text {text, terminal}` pastes text as the person would, bracketed when the program asked for it, without Enter.

  Both need the terminal to have a view.
- `hc keys <id> <keys...>` takes the names `enter`, `esc`, `tab`, `up`, single characters, and so on.

## Goals / Non-Goals

**Goals:**
- One generic, bounded op, so the Claude mod can answer dialogs. The bridge knows nothing about dialogs.
- Never interleave with the editor round trip, or with another sequence.
- Unchanged behaviour for every 1.0 client.

**Non-Goals:**
- Modifier chords (`ctrl+…`, `alt+…`), function keys, raw bytes. The vocabulary can grow later in a minor version.
- Reading the screen, or checking that a dialog is open. That is the caller's job; the mod checks between short sequences.
- `driver.keys` in KoalaVim's client driver: a follow-up in KoalaVim.
- A press-then-confirm round trip. The op reports what was pressed, not what the program did.

## Decisions

### D1. A client op plus a driver request, mirroring `editor`/`enter`
Clients call `agent.keys`, in the `agent.*` family that already holds `fill`, `submit` and `steer`. The bridge resolves the route and either runs the built-in driver or sends `driver.keys` to the client driver. That matches the existing split between `agent.*` ops and `driver.press`.

*Alternative:* let the mod call herdr-app or hc itself. Rejected by the person: the bridge is the one place that knows how to reach each agent's terminal, client drivers included, and it serializes with the editor round trip.

### D2. An abstract, closed vocabulary
```rust
enum KeyItem { Key(NamedKey), Text(String) }
enum NamedKey { Up, Down, Left, Right, Enter, Tab, Escape, Space, Backspace, Digit(u8) }
```

The vocabulary is parsed and validated once in `agent_ops::keys` (spec limits: 64 items, 1000 characters, no control characters, `gap_ms` from 0 to 1000). Each driver maps the names:

| NamedKey | herdr-app `send_key` | `hc keys` |
|---|---|---|
| Up/Down/Left/Right | `up` / `down` / `left` / `right` | same |
| Enter, Tab, Space, Backspace | `enter`, `tab`, `space`, `backspace` | same |
| Escape | `escape` | `esc` |
| Digit n | `"n"` | `"n"` |

`PressKey` (`editor`, `enter`) stays as it is for the round trip.

*Alternative:* pass keys.json strings through. Rejected: they would tie the protocol to herdr-app and open chords such as `ctrl+c`.

### D3. Sequences are lane jobs
A new job kind, `Keys { items, gap, reply }`, joins the agent's lane queue in `exchange.rs`.

- When it reaches the front it runs at once: there is no editor phase.
- The lane is held while its items are pressed. It is released on the last item or on a failure.
- The client's request awaits the job's reply.
- Queue order is first come, first served, the same as reads and delivers.

So a deliver that is waiting for its editor call delays a sequence by up to the 15 s round trip. That is acceptable: a dialog and a deliver for the same agent at once is already a conflict, and running after the round trip is the safe order.

*Alternative:* a separate mutex per agent for keys. Rejected: keys could then land in the middle of a round trip, between `ctrl-g` and the editor opening.

### D4. Built-in driver, per item
`herdr_app::press_items(…)`: for each item, try herdr-app first.
- `send_key` with the mapped name;
- `send_text` with the whole text.

If herdr-app exits non-zero or isn't found, that item falls back to `hc keys`:
- a key goes as its `hc` name;
- ASCII text goes as one argument per character, with `space` for `' '`, in one command;
- non-ASCII text gets `unsupported`.

The first item that fails stops the sequence: `unavailable` with `{pressed}`. Between items the driver sleeps `gap_ms`. The default of 50 ms is enough for Ink re-renders; the spike used 250 ms with tmux.

**Live check (task 3.3), 2026-12-17.** Claude Code in default permission mode (`claude --model haiku --permission-mode default`; the model switched to Sonnet 5.5 once plan mode was on) in an isolated herdr-app (own `HC_SESSION`, `HERDR_APP_HOME`, `XDG_*` and `AGENTS_BRIDGE_DIR`; the bridge was this checkout's debug build). A scratch JSON-lines client sent `agent.keys` for `app:t2` through the built-in driver, so `herdr-app do terminal.send_key` / `terminal.send_text` were used. Every item went through herdr-app; the `hc keys` fallback was not needed. The text path needed no change: `terminal.send_text` pastes correctly into both of Claude Code's text fields.
- **Typing a prompt:** `[{text}, {key: enter}]` put the prompt in the box and sent it.
- **Permission prompt:** the screen showed `1. Yes / 2. Yes, and always allow access to … / 3. Yes, and switch to auto mode / 4. No`. `[{key: "1"}]` ran the command: `perm-marker` was created and the screen showed `⎿  (No output)`.
- **Plan rejected with feedback:** `/plan …` led to `Ready to code? … 1. Yes, and use auto mode / 2. Yes, manually approve edits / 3. Tell Claude what to change`. `[{key: "3"}]` moved the cursor to row 3 (`❯ 3. Tell Claude what to change`). Then `[{text: "split step 3 into a write step and a separate verify step"}, {key: enter}]` ended with a revised plan with "1. Write … 2. Verify …", and the footer still said `plan mode on`. The session transcript's tool result held `the user said:\nsplit step 3 into a write step and a separate verify step`, character for character.
- **AskUserQuestion "Other":** the screen showed `1. red / 2. blue / 3. Type something else`. `[{key: down}, {key: down}]` moved to row 3, and `[{text: "teal-ish (50% green) & \"quoted\" ünï"}]` showed in the row as `❯ 3. teal-ish (50% green) & "quoted" ünï`. After `[{key: enter}]` the screen said `· Which color do you prefer? → teal-ish (50% green) & "quoted" ünï`, and the transcript's answer was the same text, so quotes, `%`, `&` and non-ASCII arrive intact through the paste.
- Digits select at once, with no Enter. Gaps of 300 ms between the `3` and the text were used; the default 50 ms was used for single-item sequences and for text followed by Enter.
- `bridge.log` had one `agent.keys … route=herdr-app items=N outcome=ok ms=…` line per sequence, and none of the typed words.

### D5. Client driver request
`client::press_keys(bridge, session, canonical, items, gap)` sends `driver.keys {agent, keys:[{key}|{text}], gap_ms}` and awaits `{}`.

- An error reply of `bad_request`, `unsupported`, or "unknown op" (the existing ops dispatch answers `bad_request`) becomes `unsupported`.
- Other errors keep their code.
- A timeout becomes `unavailable`.

The 10 s reply timeout may be short for 64 items at 1 s gaps, so the request's timeout is `10 s + items × gap_ms`.

### D6. Version and logs
- `PROTOCOL_MINOR` becomes 1. The hello check stays: the same major is accepted.
- `blog!(Level::Info, "agent.keys", agent, route, items = n, outcome, ms)`. No item contents are logged, at any level.

## Risks / Trade-offs

- [`terminal.send_text` pastes bracketed, and a dialog's text field might treat a paste differently from typing] → Verify live against Claude Code's AskUserQuestion "Other" field and plan feedback field (task 3.3). If paste misbehaves, type the text as single characters through `send_key` instead.
- [`send_key` needs the terminal to have a view, so a hidden or headless terminal fails] → The per-item fallback to `hc keys` works without a view.
- [A sequence lands on the wrong screen because the dialog closed between the caller's check and the press] → The caller sends short sequences and checks between them. The bridge can't see screens. This is documented in SPEC 9.
- [A sequence behind a deliver waits up to 15 s] → Documented. The caller's timeout must allow for it.

## Migration Plan

1. Ship the bridge, which reports protocol 1.1. Older clients are unaffected.
2. The viewer's mod starts using `agent.keys` when it sees 1.1. Before that, it publishes key-driven asks as not answerable.
3. Rollback: install the previous binary. Clients see 1.0 and stop calling `agent.keys`.
