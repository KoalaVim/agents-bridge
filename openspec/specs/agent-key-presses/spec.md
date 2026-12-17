# agent-key-presses Specification

## Purpose
Lets a client press a short, chosen sequence of keys and text in an agent's terminal through the agent's driver, so a client can answer a dialog the agent shows.

## Requirements

### Requirement: The agent.keys op
The bridge SHALL accept `agent.keys {agent, keys, gap_ms?}` from any authenticated session. Each item of `keys` is `{key}` or `{text}`. The op SHALL press the items in order in the agent's terminal and answer `{}` once every item was pressed.

#### Scenario: Answer a permission prompt
- **WHEN** a client sends `agent.keys {agent: "app:t3", keys: [{key: "1"}]}` and herdr-app reaches t3
- **THEN** the terminal receives the key `1`, and the client gets `{}`

#### Scenario: Reject a plan with feedback
- **WHEN** a client sends the keys `3`, then the text `split step 3`, then `enter`
- **THEN** the terminal receives them in that order, with the text as typed characters

### Requirement: Arguments are validated
The bridge SHALL refuse with `bad_request`, pressing nothing, in each of these cases:
- `keys` is empty or has more than 64 items;
- an item has both or neither of `key` and `text`;
- a `key` is not one of `up`, `down`, `left`, `right`, `enter`, `tab`, `escape`, `space`, `backspace`, `0`–`9`;
- a `text` is empty, longer than 1000 characters, or holds a control character;
- `gap_ms` is not an integer from 0 to 1000. The default is 50.

#### Scenario: Unknown key name
- **WHEN** a client sends `{key: "ctrl+c"}`
- **THEN** the op fails with `bad_request` and no key is pressed

#### Scenario: Text with a newline
- **WHEN** a `text` item contains a newline
- **THEN** the op fails with `bad_request`, and the client is expected to send `enter` as its own item

### Requirement: Sequences run alone
A sequence SHALL run in the agent's lane: it waits for the agent's pending editor job, if any, and no other job or sequence for that agent starts until it ends. The bridge SHALL wait `gap_ms` between items.

#### Scenario: Two sequences at once
- **WHEN** two clients send `agent.keys` for the same agent at the same moment
- **THEN** one sequence is pressed completely before the other starts

#### Scenario: During an editor round trip
- **WHEN** a sequence arrives while a deliver for that agent is waiting for its editor call
- **THEN** the sequence starts after the deliver finishes or expires

### Requirement: Routing to the agent's driver
The bridge SHALL press through the driver that reaches the agent: a client driver registered for it, the most recent first, else the built-in herdr-app driver for `app:` keys. No "editor seen" condition SHALL apply. With no driver, the op SHALL fail with `no_driver`.

#### Scenario: No driver
- **WHEN** a client sends `agent.keys` for `herdr:p5` and no client driver registered it
- **THEN** the op fails with `no_driver`

### Requirement: Client drivers answer driver.keys
For a client driver, the bridge SHALL send `driver.keys {agent, keys, gap_ms}` and relay its answer. A driver that answers `bad_request` or `unsupported` to it, which includes one that doesn't know the request, SHALL make the op fail with `unsupported`. A timeout SHALL make it fail with `unavailable`.

#### Scenario: Driver without the request
- **WHEN** a KoalaVim driver that only knows `driver.press` receives `driver.keys`
- **THEN** the client's `agent.keys` fails with `unsupported`

### Requirement: The built-in driver presses sequences
The built-in herdr-app driver SHALL press each `key` with `terminal.send_key` and type each `text` with `terminal.send_text`, falling back per item to `hc keys`. In the fallback, plain ASCII text is pressed as single-character keys, and other text fails with `unsupported`. Each command keeps the driver command timeout.

#### Scenario: herdr-app missing
- **WHEN** the `herdr-app` CLI can't be found but `hc` can
- **THEN** each key is pressed with `hc keys`, and ASCII text is pressed one character at a time

### Requirement: A failed press stops the sequence
When an item can't be pressed, the bridge SHALL stop the sequence there and fail with `unavailable`, carrying `data: {pressed}`, the count of items already pressed.

#### Scenario: Terminal gone mid-sequence
- **WHEN** the terminal closes after the second of four items
- **THEN** the op fails with `unavailable` and `data: {pressed: 2}`, and items three and four are not pressed

### Requirement: Protocol version 1.1
The `hello` result SHALL report `version {major: 1, minor: 1}`. A client speaking 1.0 SHALL be served exactly as before.

#### Scenario: Feature check
- **WHEN** a client says `hello` with version 1.0
- **THEN** the result's version is `{major: 1, minor: 1}`, and the client may call `agent.keys`

### Requirement: Logging without content
`bridge.log` SHALL record each sequence's agent, route, item count, outcome and duration. It SHALL NOT record the keys pressed or any text.

#### Scenario: A typed answer
- **WHEN** a sequence types the text `my secret`
- **THEN** `bridge.log` has a line for the sequence, and the text appears nowhere in the log
