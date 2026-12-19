# agents-bridge specification

Protocol version **1.0**. Status: draft.

`agents-bridge` is a small cross-platform program, written in Rust. It holds
**one draft prompt per coding agent** and lets any number of clients share that
draft and hand it to the agent. Typical clients:

- a web page backend;
- Neovim (KoalaVim);
- the agent's own plugin, such as the Claude Code mod.

The bridge is agent-neutral: nothing in the protocol names a particular agent.
Every integration is a client.

The key words MUST, SHOULD and MAY are used as in RFC 2119.

## 1. Overview

```
  Claude mod      KoalaVim       viewer backend      any other client
  (plugin)        (editor,        (ui)
     │             driver)          │
     │ HTTP          │ JSON lines   │ JSON lines
     └───────────────┴──────┬───────┘
                            ▼
             agents-bridge serve   127.0.0.1:<port>, token
             drafts · editor exchange · agents · drivers
                ▲                          │
   editor.call  │                          │ key presses
                │                          ▼
   agents-bridge editor <file>        herdr-app / client drivers
   (the agent's $EDITOR)                   │
                ▲                          ▼
                └──────────────────── coding agent (Ctrl-G)
```

It reaches an agent through one of two adapters:

- **Plugin path:** the agent runs a plugin that registers with the bridge and
  can read, fill, submit or steer its own prompt box.
- **Editor path:** the agent supports `$EDITOR`, as Claude Code, Codex and
  others do with Ctrl-G. The bridge's editor entry point is set as `$EDITOR`.
  1. A *driver* presses the editor key in the agent's terminal.
  2. The agent runs the editor entry point on its prompt file.
  3. The bridge swaps text into or out of that file.

## 2. Program surface

One executable with these modes:

| Invocation | Mode |
|---|---|
| `agents-bridge serve [--detach]` | Run the bridge server (section 4). |
| `agents-bridge editor <file>` | Editor command (section 10). `agents-bridge editor` is what goes in `$EDITOR` (10.6). |
| `agents-bridge status` | Print the discovery info and whether the server answers. Exits 0 if it does, 1 if not. |
| `agents-bridge stop` | Ask the running server to exit (`shutdown` op). |
| `agents-bridge config` | Print the editor pane settings a server started now would use, and where they come from (4.7). Never starts or contacts the server; exits 0. |

- **Extra arguments.** Agents may pass more than a file, for example
  `+<line> <file>`. The editor mode MUST treat the **last** argument as the
  file and ignore the rest.

## 3. Terms

| Term | Meaning |
|---|---|
| Agent | One running coding-agent process, addressed by an agent key. |
| Agent key | String identifying an agent (section 5). |
| Draft | `{text, rev}` held per agent. |
| Revision (`rev`) | Unsigned integer, starts at 0, increases on every accepted change. |
| Round trip | One cycle of: key press, agent runs the editor command, bridge answers. |
| Client | Anything connected to the bridge after a successful `hello`. |
| Claim | A client's statement that it has the agent's prompt open in an editor. |
| Driver | Something that can press keys in an agent's terminal. |
| State dir | Per-user directory holding the discovery file, the lock and the drafts. |

## 4. Server, state and discovery

### 4.1 State dir

The first match wins:

1. `$AGENTS_BRIDGE_DIR`, if set and non-empty.
2. Linux: `$XDG_STATE_HOME/agents-bridge`, defaulting to
   `~/.local/state/agents-bridge`.
3. macOS: `~/Library/Application Support/agents-bridge`.
4. Windows: `%LOCALAPPDATA%\agents-bridge`.

Permissions:

- On unix the directory MUST be created with mode `0700`, and every file the
  bridge writes there with `0600`.
- On Windows the directory is under the user's profile. The bridge SHOULD NOT
  widen its access list.

### 4.2 Files

| File | Purpose |
|---|---|
| `bridge.lock` | Single-instance lock, an exclusive OS file lock held for the server's life. |
| `bridge.json` | Discovery (4.3). |
| `drafts.json` | Persisted drafts (6.6). |
| `config.json` | Optional settings written by the person, never by the server (4.7). |
| `bridge.log` | Debug log (4.2.1). `bridge.log.1` is the previous one. |

#### 4.2.1 Logging

The server appends one line per event to `bridge.log`, created `0600` like the
other files. The line is `<RFC 3339 UTC time with milliseconds> <LEVEL> <event>
<key>=<value>...`; a value with spaces, quotes or `=` is double-quoted. At about
1 MiB the file is renamed to `bridge.log.1` (replacing the old one) and a new
file starts, so two files at most are kept. `AGENTS_BRIDGE_LOG` sets the level:
`off`, `error`, `warn`, `info` (default) or `debug`. Warn covers invalid
settings (4.7). Info covers the server's start
(with the launcher's pid and command line) and stop (with the reason), sessions,
`hello`, registrations, failed requests, daemon-to-client requests and the
editor round trip, and each `agent.keys` sequence (9.6: its agent, route, item
count, outcome and duration). Debug adds every request and every draft change.
The token and draft texts are never logged; a text appears only as its length
and a short hash. The keys and text of an `agent.keys` sequence are never
logged, at any level.

### 4.3 Discovery file `bridge.json`

```json
{ "pid": 1234, "port": 51234, "token": "<43 chars base64url>",
  "version": "0.1.0", "protocol": { "major": 1, "minor": 2 },
  "editor": "/abs/path/to/agents-bridge editor",
  "editor_pane": { "direction": "right", "size": 0.5 } }
```

- **When it is written:** atomically (temp file then rename, mode 0600), and
  only **after** the listener is bound.
- **Removal:** on clean exit, and only if the file is still this server's,
  which means it holds this server's pid.
- **`token`:** 32 random bytes from the OS RNG, encoded as base64url without
  padding. It is regenerated on every start.
- **`editor`:** the `$EDITOR` value for this install (10.6): the server
  binary's absolute path, double-quoted if it contains whitespace, followed
  by ` editor`.
- **`editor_pane`:** the prompt editor pane layout in effect (4.7), always
  present. A reader that finds it missing (a file from an older server) MUST
  treat it as `right` and `0.5`. Clients that do not know the field ignore it.

### 4.4 Starting and finding the server

Clients find the server in these steps:

1. Read `bridge.json`.
2. If it is missing, or a connection plus `hello` fails, the server is not
   running.
3. A client MAY then start it by running `agents-bridge serve --detach`. It
   then polls `bridge.json` and retries `hello` for up to 3 s.

Single instance:

- `serve` MUST take `bridge.lock` before binding.
- If the lock is held, `serve` exits 0 without doing anything, because another
  server is already running. Concurrent starts are therefore safe.
- `--detach` starts the server in the background, detached from the terminal,
  and returns once `bridge.json` is written or after 3 s.

The editor command MUST NOT start the server (10.4).

### 4.5 Idle exit

- Every request resets the idle timer.
- While any session is open (on either transport), the server stays up.
- With no sessions and no requests for **10 minutes**, the server SHOULD exit.

Shutdown, whether on idle, on the `shutdown` op, or on a signal or console
close event:

- close all sessions, which fails their pending daemon requests;
- release the lock;
- remove `bridge.json`.

### 4.6 Restart safety

- Drafts and history survive a restart (6.6).
- Sessions, plugin registrations, driver registrations, claims, subscriptions
  and pending round trips do not survive.
- Clients MUST, on reconnect: re-read `bridge.json` (the port and token
  change), say `hello` again, register again, claim again and subscribe again.

### 4.7 Editor pane settings: `config.json`

An optional `config.json` in the state dir sets the layout of the pane a
prompt editor client opens beside an agent's pane. The bridge only publishes
the values (4.3); the editor client splits the pane, through its host, with
them.

```json
{ "editor_pane": { "direction": "down", "size": 0.35 } }
```

| Field | Values | Default |
|---|---|---|
| `editor_pane.direction` | `"right"` or `"down"`: the side of the agent's pane the editor opens on | `"right"` |
| `editor_pane.size` | a number greater than 0 and less than 1: the editor's share of the agent's pane | `0.5` |

- **Read once, at server start.** A change takes effect on the next start
  (`agents-bridge stop`, then any client starts the server again).
- **Missing file or field:** the default, silently.
- **Never stops the server.** A file that is unreadable, is not JSON, is not
  an object, or whose `editor_pane` is not an object is ignored as a whole;
  an invalid field (a `direction` other than the two values, a `size` that is
  not a number in the open interval (0, 1)) takes its default while valid
  fields are kept. Each problem is one `WARN config.invalid` line in
  `bridge.log` naming the file and the field. Unknown keys are ignored.
- **Published** as `bridge.json`'s `editor_pane` (4.3): the values in effect,
  after defaults.
- **`agents-bridge config`** applies the same rules to the file and prints
  `direction <d>`, `size <n>` and `source <path of config.json | defaults>`,
  one per line, on stdout; warnings go to stderr. It does not start the server
  or need one running, and exits 0.

## 5. Agent keys

### 5.1 Format

```
<host>:<id>[@<scope>]
session:<id>
```

- `host` matches `[a-z][a-z0-9-]{0,31}`.
- `id` is non-empty and contains no `@`.
- `scope` is optional. It is the host instance's identity, typically its
  socket path, so that equal ids under different host instances don't collide.
  An empty scope after `@` is the same as no scope.
- `session` is reserved: `session:` keys take no scope, and everything after
  `session:` is the id.
- Defined hosts:

| Host | Meaning | Built-in driver |
|---|---|---|
| `app` | herdr-app terminal | yes (11.1) |
| `herdr` | herdr multiplexer pane | no; needs a client driver |
| `nvim` | Neovim terminal buffer | no; needs a client driver |
| other | any host a client driver claims | no |

### 5.2 Caller key (editor command)

The editor command derives its own agent's key from its environment. The first
match wins:

1. `AGENTS_BRIDGE_AGENT`: used as is. This lets any host or wrapper name the
   agent explicitly.
2. `HERDR_PANE_ID`: `herdr:$HERDR_PANE_ID`, plus `@$HERDR_SOCKET_PATH` when
   that is non-empty.
3. `HC_TERMINAL_ID`: `app:$HC_TERMINAL_ID`, plus `@$HC_TERMINAL_SOCKET` when
   that is non-empty.
4. None of these: there is no key, and the command goes straight to fallback
   (10.5).

The innermost host wins. A herdr pane running inside a herdr-app terminal is
keyed by the pane.

### 5.3 Canonical keys and aliases

- Host keys are canonical.
- A `session:` key is canonical only until a plugin links it to a host key
  (`register` with both `session` and `agent`). From then on it is an
  **alias**: everything addressed to it acts on the host key's entry.
- On linking, if a `session:` entry existed:
  - its draft and history merge into the host key's (6.5);
  - its "editor seen" flag carries over;
  - the session entry is removed and only the alias remains.
- Any well-formed key is addressable. The entry MUST be created on first use by
  any request that takes an `agent`.
- A malformed key fails with `bad_request`.
- Events always carry the **canonical** key.

## 6. Drafts

### 6.1 State

Per canonical key: `{text, rev, touched, history[]}`.

- An unknown agent reads as `{text: "", rev: 0}`.
- `touched` is updated on every read or write, and drives pruning.

### 6.2 Client write: `draft.put {agent, text, base, force?}`

1. If `text` equals the current text, the write succeeds **without** a new
   revision and without an event, whatever `base` is.
2. If `base` is not the current `rev` and `force` is not true, the write fails
   with `conflict`, carrying `data: {text, rev}` for the current draft. The
   draft is unchanged.
3. Otherwise the text is set and `rev` is incremented. With `force`, the
   replaced text goes to history with reason `forced`.

On success the result is `{text, rev}`, and `draft.changed` goes to
subscribers.

### 6.3 Bridge writes (no revision check)

| Cause | New text | History reason for the old text | Bumps `rev` if equal |
|---|---|---|---|
| Plugin `read` result | box text | `replaced` | no |
| Editor-path read captured | file text | `replaced` | no |
| `editor.open` capture | file text | `replaced` | no |
| Successful submit or steer | `""` | — | **yes** |
| `history.restore` | entry text | `restored` | no |

### 6.4 History

- Newest first, at most **20** entries per agent.
- Each entry is `{id, text, at, reason}`:
  - `at` is in Unix milliseconds;
  - `reason` is `forced`, `fill`, `expired`, `replaced` or `restored`;
  - `id` is per agent and only increases.
- Blank or whitespace-only texts are never added.
- Adding a text that is already present removes the older entry first.
- Texts that never were the draft are kept too:
  - **expired delivery:** the undelivered text, with reason `expired`;
  - **editor-path fill over a different box:** the file's previous non-blank
    text, with reason `fill`.

`history.restore {agent, id}` makes the entry's text the draft (6.3). An
unknown id fails with `bad_request`.

### 6.5 Merge on linking

Let A be the session record and B the host-key record.

- If B does not exist, A moves over unchanged.
- Otherwise:
  - the kept text is B's when B's text is non-empty, else A's;
  - `rev = max(A.rev, B.rev) + 1`;
  - history is both histories, plus the other text with reason `replaced` when
    it is non-empty and differs from the kept text. It is sorted newest first
    and capped at 20.
  - history ids are **not** renumbered: entries keep their ids. When two
    entries share an id, the later-sorted one gets a fresh id, counting up
    from `max(A.hseq, B.hseq) + 1`. The merged record's `hseq` (the last id
    issued) is the largest id issued, so ids only increase (6.4).
- `draft.changed` is emitted for the host key.

### 6.6 Persistence

- The file is `drafts.json`:
  `{"v":1,"agents":{<key>:{"text","rev","touched","hseq","history"}}}`.
  `hseq` is the last history id the agent issued.
- Every change is written atomically: temp file then rename, 0600 on unix.
- Writes MAY be coalesced, but the file MUST be written within 1 s of a
  change, and again on shutdown.
- A failed write never fails an operation.
- On load, invalid entries are skipped, and an unreadable file means starting
  empty.
- On start, entries untouched for **7 days** are dropped.

## 7. Transport

### 7.1 Listener

- One TCP listener on **127.0.0.1**, on a port the OS picks (bind to port 0).
  It MUST NOT bind to any other address.
- The first byte a connection sends selects its protocol:
  - `{` (after optional whitespace): **JSON lines** (7.2);
  - an ASCII letter: **HTTP/1.1** (7.3);
  - anything else: close the connection.
- If no byte arrives within 5 s, the connection is closed.

### 7.2 JSON lines

- Full duplex. Each message is one JSON object on one line, ending in `\n`.
  Blank lines are ignored.
- The first message MUST be `hello` carrying the token (8.2).
- A line that isn't JSON is answered with
  `{"t":"res","id":null,"ok":false,"error":{"code":"bad_request","message":"not JSON"}}`.
  The connection stays open.
- Line limit is **4 MiB**. A connection whose unterminated buffer grows past
  that is closed.
- One connection is one session.

### 7.3 HTTP: for clients that can only speak HTTP

| Route | Behaviour |
|---|---|
| `GET /v1/stream?client=<id>` | `200`, content type `application/x-ndjson`. Events and daemon-to-client requests, one JSON message per line. The server ends it after **50 s**; the client reconnects. A new stream for the same id replaces the old one. Messages that arrive while no stream is open are queued and flushed on the next stream. |
| `POST /v1/rpc?client=<id>` | The body is one message. A `req` is answered with its `res` as the body (status 200). A `res` is answered with `{"ok":true}`. Bad JSON returns 400, a body over 4 MiB returns 413. |

- A client id MUST match `^[A-Za-z0-9_.:-]{1,128}$`; otherwise 400.
- One client id is one session. A stream MAY be opened before `hello`: it
  creates the session, but nothing is sent on it until `hello` succeeds.
- The first message posted in a session MUST be `hello` (8.2).
- The session ends **10 s** after the later of: its last stream closed, its
  last POST was answered. A POST still awaiting its reply keeps the session
  alive.
- Any other path returns 404.

### 7.4 Access control (MUST)

Any local process, and any web page in a browser, can connect to a loopback
port, and a client that can call `agent.submit` can make an agent run
arbitrary prompts. So:

1. **Token.**
   - Over JSON lines it goes in `hello.args.token`.
   - Over HTTP, every request MUST carry `Authorization: Bearer <token>`.
   - It is compared in constant time.
   - Failure:
     - JSON lines gets an `unauthorized` reply, after which the connection is
       closed;
     - HTTP gets status 401 and no session is created.
2. **Host.** An HTTP request's `Host` MUST be `127.0.0.1:<port>` or
   `localhost:<port>`; otherwise 403. This stops DNS rebinding.
3. **Origin.** An HTTP request that carries any `Origin` header MUST be
   refused with 403, because no browser is a legitimate client. Web UIs
   connect through their own backend, which is a client.
4. **No CORS.** The server MUST NOT send any `Access-Control-*` header.

The token is readable only by the user, because `bridge.json` is 0600 inside a
0700 directory (4.1). This gives the TCP port the same access boundary that a
Unix socket's file permissions would.

## 8. Protocol

### 8.1 Messages

```jsonc
{"t":"req","id":<string|number>,"op":"<op>","args":{...}}
{"t":"res","id":<id>,"ok":true,"result":{...}}
{"t":"res","id":<id>,"ok":false,"error":{"code":"<code>","message":"...","data":<any>}}
{"t":"evt","ev":"<event>","agent":"<canonical key>","data":{...}}
```

- Requests go both ways. Daemon-originated ids are strings (`d1`, `d2`, …) per
  session.
- Replies may come in any order; clients match them by `id`.
- A `req` with no id or no string `op` fails with `bad_request`.
- Unknown fields MUST be ignored.

### 8.2 `hello`

Request args:

```json
{ "version": { "major": 1, "minor": 0 }, "role": "<role>", "name": "<display name>", "token": "<token>" }
```

The checks, in this order:

1. **Token.** A wrong or missing token fails with `unauthorized`, and the
   connection or session closes.
2. **Version.** A different `major` fails with `version`, carrying
   `data: {"speaks":[1]}`, and closes. Minor versions are additive: a client
   MUST tolerate unknown events and fields.
3. **Role.** An unknown role fails with `bad_request`, and the session stays
   open.

Any other op before a successful `hello` fails with `bad_request`.

The result is `{ "version": {major, minor}, "session": "<session id>" }`,
with the bridge's own version: **1.2**. A client reads the minor to learn
which optional ops and keys exist: `agent.keys` (8.5, 9.6) is there from 1.1,
and its `backtab` key from 1.2. A client that says 1.0 or 1.1 is served
exactly as before. A session
id is `s<pid>-<n>` (the server's process id and a per-run counter), so
ids are unique across server restarts.

`name` labels this client in `by` fields and in claim lists. It defaults to
the session id.

### 8.3 Roles

| Role | Typical client | Event routing |
|---|---|---|
| `editor` | Neovim and other prompt editors | receives `editor.open` when no claim is held |
| `plugin` | the agent's own plugin | — |
| `driver` | a client that can press keys | — |
| `ui` | web backends, dashboards | — |
| `editor-call` | the one-shot editor command | — |

Roles do not restrict which ops a client may send; they only affect routing.

### 8.4 Error codes

| Code | Meaning |
|---|---|
| `unauthorized` | Missing or wrong token. |
| `version` | Unsupported major version. |
| `bad_request` | Malformed args, unknown op, nothing to submit, unknown history id, an invalid `agent.keys` sequence (9.6). |
| `conflict` | Stale `base`; `data` is the current `{text, rev}`. |
| `unsupported` | No adapter can do this op for this agent; the agent's client driver does not know `driver.keys`; non-ASCII text through the `hc` fallback (11.1). |
| `no_driver` | Op needs key presses and no driver reaches the agent. |
| `not_applied` | The plugin answered `applied:false`; `data` is `{reason}`. |
| `expired` | Editor round trip not picked up in time. |
| `unavailable` | Plugin or driver gone, timed out or failed; other internal failure. An `agent.keys` failure carries `data: {pressed}` (9.6). |

### 8.5 Client-to-daemon ops

| Op | Args | Result |
|---|---|---|
| `subscribe` | `{agent}` or `{}` (all) | `{claims}` |
| `unsubscribe` | `{agent}` or `{}` (all) | `{}` |
| `draft.get` | `{agent}` | `{agent, text, rev, ops}` |
| `draft.put` | `{agent, text, base, force?}` | `{text, rev}` |
| `history.list` | `{agent}` | `{entries}` |
| `history.restore` | `{agent, id}` | `{text, rev}` |
| `editor.claim` | `{agent}` | `{claims}` |
| `editor.release` | `{agent}` | `{released}` |
| `editor.call` | `{agent, file}` | answer (10.2) |
| `agent.ops` | `{agent}` | `{agent, ops}` |
| `agent.read` | `{agent}` | `{text, rev}` |
| `agent.fill` | `{agent, text?}` | `{}` |
| `agent.submit` | `{agent, text?}` | `{text: "", rev}` |
| `agent.steer` | `{agent, text?}` | `{text: "", rev}` |
| `agent.keys` | `{agent, keys, gap_ms?}` | `{}` |
| `plugin.register` | `{agent?, session?, ops}` | `{agent}` |
| `driver.register` | `{agents}` | `{}` |
| `shutdown` | `{}` | `{}`, then the server exits |

- **`subscribe`:** `{agent}` adds that agent to the session's set; `{}`
  subscribes to all.
- **`unsubscribe`:** `{agent}` removes that agent; `{}` clears everything.
- **`claims`:** a map from canonical key to the claimant's name.
- **`draft.get`:** `agent` in the result is the canonical key; `ops` is
  defined in 9.2.
- **`draft.put`:** `text` must be a string and `base` an integer.
- **`agent.fill`:** without `text`, the current draft is used. The draft is
  not changed.
- **`agent.submit` and `agent.steer`:** without `text`, the current draft is
  used.
- **`agent.keys`** (since 1.1): presses `keys` in the agent's terminal
  through its driver and answers once all were pressed. `keys` is a list of
  `{key}` or `{text}` items, and `gap_ms` is the pause between items. The
  vocabulary, limits, ordering and errors are in 9.6.
- **`plugin.register`:** at least one of `agent` or `session` is required.
  `ops` lists the subset of `read`, `fill`, `submit`, `steer` the plugin can
  do; unknown ops are dropped. An agent has at most one plugin: a newer
  registration for the same agent replaces the older one (8.8).
- **`driver.register`:** `agents` is a list of keys (aliases allowed). It
  replaces this session's driven set.

### 8.6 Events

| Event | Data | Sent to |
|---|---|---|
| `draft.changed` | `{text, rev, ops, by?}` | subscribers of the agent |
| `editor.open` | `{text, rev}` | the claimant if claimed, else `editor`-role subscribers |
| `editor.released` | `{}` | the previous claimant, when another session takes the claim |
| `delivered` | `{}` | subscribers |
| `expired` | `{text}` | subscribers |

- A session subscribed through an alias receives the events of the canonical
  key.
- `by` is the `name` of the session whose request caused the change, when
  there is one.
- `draft.changed` MUST also be emitted with the current draft whenever the
  agent's `ops` may have changed:
  - a plugin registers or leaves;
  - a driver registers, changes its set or leaves;
  - the agent calls the editor command for the first time.

### 8.7 Claims

- At most one claimant per canonical agent.
- `editor.claim` replaces the existing claimant, and that claimant gets
  `editor.released`.
- A session's claims are dropped when it closes.
- While a claim is held, `editor.open` goes to the claimant only.
- A claimant counts as "an editor client present" for 10.3.

### 8.8 Daemon-to-client requests

| Op | Sent to | Args | Expected result |
|---|---|---|---|
| `read` | plugin | `{agent}` | `{text, cursor?}` |
| `fill` | plugin | `{agent, text}` | `{applied, reason?}` |
| `submit` | plugin | `{agent, text}` | `{applied, reason?}` |
| `steer` | plugin | `{agent, text}` | `{applied, reason?}` |
| `driver.press` | driver | `{agent, key}` | `{}` |
| `driver.keys` | driver | `{agent, keys, gap_ms}` | `{}` |

- `key` is `"editor"` (open the external editor, Ctrl-G) or `"enter"` (send
  the prompt). The driver maps them to its own key names.
- `driver.keys` (since 1.1) carries an `agent.keys` sequence (9.6): `keys` is
  the validated list of `{key}` and `{text}` items, and `gap_ms` the pause
  between items (already defaulted). The driver presses them in order and
  answers `{}` when all were pressed. If it fails midway it answers an error
  with `data: {pressed}`, the count already pressed. A driver that answers
  `bad_request` or `unsupported`, which includes one that does not know the
  request, makes the op fail with `unsupported`. Its reply timeout is **10 s
  plus `gap_ms` per item**, not 10 s.
- `cursor` in a `read` result is a character offset and is informational.
- The reply timeout is **10 s**. On timeout the request fails with
  `unavailable`.
- An error reply keeps its code, or becomes `unavailable` if it has none.
- A plugin MUST answer `submit` as soon as the text is accepted, not when the
  agent's turn ends.
- **Newest plugin wins.** When a session registers as plugin for an agent that
  already has one, the new registration replaces the old. Requests pending on
  the replaced plugin fail with `unavailable`, and subscribers get
  `draft.changed` with the new `ops`.

When a session closes:

- its pending daemon requests fail with `unavailable`;
- its plugin and driver registrations and its claims are removed;
- the agents' entries and aliases stay.

## 9. Agent operations

### 9.1 Adapter choice

For op ∈ {read, fill, submit, steer}:

1. If the registered plugin declares the op, use the **plugin** path.
2. Otherwise, if op ∈ {read, fill, submit} **and** the agent has called the
   editor command at least once ("editor seen") **and** a driver can reach it,
   use the **editor** path.
3. Otherwise fail:
   - an editor op with no driver: `no_driver`;
   - every other case: `unsupported`.

Steer has no editor path.

### 9.2 `ops`

`{read, fill, submit, steer}`, each `"plugin" | "editor" | null`, as computed
by 9.1.

### 9.3 Read

- **Plugin path:** call `read`. A result without a string `text` fails with
  `unavailable`. Otherwise the text becomes the draft (6.3).
- **Editor path:** enqueue a *read* round trip with a key press (10.1). The
  captured file text becomes the draft. Expiry fails with `expired`.

Both paths return the resulting draft.

### 9.4 Fill

- **Plugin path:** `fill`. `applied:false` fails with `not_applied`.
- **Editor path:** enqueue a *deliver* round trip with a key press. Expiry
  fails with `expired`; the text is already in history.

The draft is not modified.

### 9.5 Submit and steer

- The text is the given text, or the current draft when none is given. A blank
  text fails with `bad_request`.
- **Plugin path:** `submit` or `steer`. `applied:false` fails with
  `not_applied`.
- **Editor path (submit only):**
  1. deliver as in fill. The delivery counts as done only once the editor
     command has written the file and closed its connection (10.4);
  2. then wait **150 ms**, so the agent re-reads the file;
  3. press `enter` through the driver. A driver failure keeps its code.
- On success the draft becomes `""` with a bumped revision.
- On any failure the draft is unchanged.

### 9.6 Key presses: `agent.keys`

`agent.keys {agent, keys, gap_ms?}` (since protocol 1.1) presses a short
sequence in the agent's terminal, so a client can answer a dialog the agent
shows (a permission prompt, a plan approval). The bridge knows nothing about
dialogs: it presses what it is told.

**Items.** Each item of `keys` is exactly one of:

- `{key}`, one of `up`, `down`, `left`, `right`, `enter`, `tab`, `backtab`
  (Shift+Tab, `ESC [ Z`; since protocol 1.2), `escape`, `space`, `backspace`,
  `0` to `9`;
- `{text}`, literal text typed as the person would. It has no Enter: send
  `{key: "enter"}` as its own item.

There are no modifier chords (`ctrl+c`), function keys or raw bytes.

**Validation.** The op fails with `bad_request`, pressing nothing, when:

- `keys` is empty or has more than **64** items;
- an item has both or neither of `key` and `text`;
- a `key` is not in the list above;
- a `text` is empty, longer than **1000** characters, or holds a control
  character (a newline or tab included);
- `gap_ms` is not an integer from 0 to **1000**. The default is **50**.

**Routing.** The driver is the one that reaches the agent (11): a client
driver, else the built-in one for `app:` keys. No "editor seen" condition
applies. With no driver the op fails with `no_driver`.

**Ordering.** A sequence is a job in the agent's lane (10.1). It waits for the
agent's pending round trip, if any, and for the jobs queued before it; then it
runs alone, and no other job or sequence for the agent starts until it ends.
So a sequence behind a deliver that waits for its editor call starts up to
15 s late. The bridge waits `gap_ms` between items, not before the first or
after the last.

**Result.** `{}` once every item was pressed. A failed item stops the
sequence: the op fails with `unavailable` and `data: {pressed}`, the number of
items already pressed. A client driver's error keeps its code (a code that
means "no such request" becomes `unsupported`, 8.8).

**Callers check the screen.** The bridge reports what it pressed, not what the
program did, and cannot see the screen. A dialog may close between the
caller's check and the press, and the keys would land on the next screen. A
caller therefore sends short sequences and reads the screen between them.

**Log.** Each sequence is one Info line, `agent.keys`, with `agent`, `route`
(`client`, `herdr-app`, `hc`, or `mixed` when the built-in driver used both
for different items), `items`, `outcome` (`ok` or the error code) and `ms`.
It never holds the keys or the text.

## 10. Editor round trip

### 10.1 Exchange (server side)

Per canonical agent:

- **At most one pending job.** Later ones wait in a FIFO queue. The jobs are
  round trips (read, deliver) and key sequences (`agent.keys`, 9.6). A key
  sequence has no editor call and no timeout: it is pending while its items
  are pressed, and it ends when the last one is pressed or one fails.
- A round trip becomes pending when it enters an empty lane, or when the one
  before it ends. At that moment:
  - if the job asks for a press, the bridge has a driver press `editor`. A
    failed press is ignored; the round trip expires;
  - its timeout of **15 s** starts when the press attempt returns (at once if
    there is no press), so a slow driver does not eat into the agent's time.
    The agent may run the editor command late (about 11-19 s after the first
    press once it starts), and a late call that finds the job already expired
    is case 3. `AGENTS_BRIDGE_ROUND_TRIP_MS` sets the timeout in milliseconds.
- On timeout:
  - a deliver job's text goes to history as `expired`, and
    `expired {text}` is emitted;
  - the job fails with `expired`;
  - the next queued job starts.

### 10.2 `editor.call {agent, file}` answers

| Answer | Editor command does |
|---|---|
| `{"write": "<text>"}` | Overwrite the file with the text (UTF-8), exit 0. |
| `{"read": true}` | Leave the file unchanged, exit 0. |
| `{"opened": true}` | Leave the file unchanged, exit 0. A client has it. |
| `{"fallback": true}` | Run the fallback editor (10.5). |

### 10.3 Deciding the answer

First, mark the agent "editor seen". If this is the first time, emit
`draft.changed` with the new `ops` after answering. Then:

1. **A deliver job is pending.**
   1. Take it off the lane *before any await*, so a concurrent call can't take
      it too.
   2. Read the file. If it is readable, non-blank and different from the
      delivered text, add its content to history as `fill`.
   3. Answer `write`.
   4. When the editor command's connection closes (it has written the file),
      emit `delivered`; the job succeeds and the next one starts. If the
      connection is not closed within 2 s, the delivery is confirmed anyway.
2. **A read job is pending.** Take it and read the file.
   - Read fails: the job fails with `unavailable`, and the answer is
     `fallback`.
   - Otherwise: the file text becomes the draft, the job succeeds, the next
     one starts, and the answer is `read`.
3. **Nothing is pending** (the person pressed the editor key themselves).
   - No claimant and no `editor`-role subscriber: answer `fallback`.
   - The agent has no fill path (`ops.fill` is `null`): answer `fallback`,
     because the client could never hand the text back.
   - Otherwise read the file:
     - read fails: answer `fallback`;
     - otherwise decide who wins (10.3.1), `editor.open {text, rev}` is
       routed per 8.7 with the resulting draft, and the answer is `opened`.

#### 10.3.1 Draft or box (case 3)

The bridge keeps, per agent, `box_rev`: the draft revision at which the prompt
box was last known to be at least as new as the draft. It is set to the draft's
current `rev` after: an editor-path read captured (10.3 case 2) or a plugin
`read`; a delivery confirmed (case 1.4) or a plugin `fill`, `submit` or `steer`
applied; a case 3 call where the box won. It is memory only: after a restart it
is unset, which counts as 0.

The **draft wins** when all of these hold:

- `box_rev < draft.rev`: the draft changed since (a client `draft.put`,
  `history.restore`, or a merge on linking; bridge writes above never leave
  the draft newer);
- the draft is not blank;
- the box text differs from the draft.

Then the draft is not modified (no `rev` change, no `draft.changed`), the box
text goes to history as `replaced` (so it can be restored), the file is left
as it is, and `editor.open` carries the draft's text. `box_rev` is unchanged:
until a delivery reaches the box, the next press picks the draft again.

Otherwise the **box wins**: the file text becomes the draft (6.3, no bump when
equal) and `box_rev = draft.rev`. Equal texts are therefore a no-op.

`bridge.log` records the outcome in `editor.open` as `case=3-draft-newer` or
`case=3-box-wins`.

### 10.4 Editor command (client side)

`agents-bridge editor <file>`:

1. Make `<file>` absolute.
2. Derive the agent key (5.2). If there is none, go to step 6.
3. Read `bridge.json`. If it is missing or unreadable, go to step 6.
4. Connect to `127.0.0.1:<port>` within **500 ms**.
   - Send `hello` with role `editor-call`, name `agents-bridge-editor` and the
     token, then `editor.call`. Send both together, without waiting for the
     hello reply.
   - Wait up to **10 s** for the `editor.call` reply.
5. Act on the answer:
   - `write`: write the file, then close the connection, then exit 0. The
     bridge treats the close as confirmation that the file is written;
   - `read` or `opened`: exit 0;
   - anything else (connect failure, timeout, a failed `hello`, an error
     reply, or `fallback`): go to step 6.
6. Run the fallback editor (10.5).

The command MUST NOT start the server.

**Invariant:** the editor key never hangs and never loses the prompt.

### 10.5 Fallback editor

The candidates, in order:

1. `$AGENTS_BRIDGE_FALLBACK_EDITOR`
2. `$VISUAL`
3. `$EDITOR`
4. the OS default: `vi` on macOS and Linux, `notepad` on Windows.

Skip a candidate that is empty, or whose first word's base name contains
`agents-bridge`. This prevents `$VISUAL` or `$EDITOR` from pointing back at
us and looping.

How a candidate runs (the value may carry arguments, such as `code -w`):

- **unix:** `sh -c '<cmd> "$@"' sh <file>`
- **Windows:** `cmd /d /s /c "<cmd> "<file>""`

Either way, stdio and the environment are inherited, and the command waits
for the editor.

Exit codes:

- Exit with the editor's exit code. If it was killed by a signal, exit 128; on unix this includes a shell exit code of `128 + n` (129–192), which is how shells such as dash report a child killed by signal `n`.
- A candidate that wasn't found moves on to the next one. "Not found" is:
  - unix: exit 127, or a failed spawn;
  - Windows: a command word `cmd` cannot resolve (not a built-in, an
    existing path, or a file in the current dir or on `PATH` with a `PATHEXT`
    extension), exit 9009, or a failed spawn. `cmd /d /s /c` exits 1, not
    9009, for an unknown command, so the exit code alone is not enough.
- If nothing runs, print
  `agents-bridge: no editor to fall back to; set AGENTS_BRIDGE_FALLBACK_EDITOR`
  to stderr and exit 1.

### 10.6 The `$EDITOR` value

- `$EDITOR` is `<path to agents-bridge> editor`, with the path double-quoted
  when it contains whitespace. `bridge.json`'s `editor` field holds this value
  for the running server's binary (4.3). Installers print it.
- The agent runs it the usual way, through a shell or by splitting on
  whitespace, and appends the prompt file (and possibly `+<line>`, 2).
- **Releasing the agent.** The editor command never waits for a person's edit.
  Each answer (10.2) ends the command within the 10 s answer limit, and
  `opened` ends it as soon as an editor client has the prompt. The agent gets
  its screen back at once, so it does not sit frozen while the prompt is
  edited elsewhere. The edited text returns later as a fill (9.4). This is
  what keeps the conversation usable; no special executable name is needed.

## 11. Drivers

### 11.1 Built-in: herdr-app

This driver reaches `app:` keys on every OS.

1. Press with:
   `herdr-app do terminal.send_key '{"terminal":"<id>","keys":"<k>"}'`
   - `<k>` is `ctrl-g` for `editor` and `enter` for `enter`.
   - When the key has a scope, `HC_TERMINAL_SOCKET=<scope>` is set in the
     command's environment.
2. If that exits non-zero or can't be spawned, fall back to
   `hc keys <id> <k>`, where `<k>` is `ctrl+g` or `enter`.
3. If both fail, the press fails with `unavailable`.
4. Each command has a **5 s** timeout. Arguments are passed as a vector, never
   through a shell.

**Sequences** (`agent.keys`, 9.6) are pressed one item at a time, `gap_ms`
apart, and each item takes steps 1 to 4 on its own:

- a `{key}` item is `herdr-app do terminal.send_key '{"terminal":"<id>","keys":"<k>"}'`;
- a `{text}` item is `herdr-app do terminal.send_text '{"terminal":"<id>","text":"<text>"}'`,
  which pastes the whole text as the person would (bracketed when the program
  asked for it) and sends no Enter;
- the fallback is one `hc keys <id> <k>...` command per item.

| Key | `<k>` for `send_key` | `<k>` for `hc keys` |
|---|---|---|
| `up`, `down`, `left`, `right`, `enter`, `tab`, `space`, `backspace` | the same | the same |
| `backtab` | `shift-tab` | `shift+tab` |
| `escape` | `escape` | `esc` |
| `0` to `9` | the digit | the digit |

In the `hc` fallback a `{text}` item is pressed as single-character keys, one
argument per character with `space` for a space, in one command. That works
only for ASCII text: other text fails with `unsupported`. The first item that
cannot be pressed stops the sequence (`unavailable` or `unsupported`, with
`data: {pressed}`). `send_key` and `send_text` need the terminal to have a
view; `hc keys` does not.

Finding the CLIs:

- Search `PATH` first (on Windows, using `PATHEXT`).
- Then the per-OS bundle locations:

| OS | `herdr-app` | `hc` |
|---|---|---|
| macOS | `~/Applications/Herdr.app/Contents/MacOS/Herdr`, `/Applications/Herdr.app/Contents/MacOS/Herdr` | `~/.local/share/herdr-core/current/Contents/MacOS/herdr-core` |
| Linux | TBD by herdr-app packaging | TBD |
| Windows | TBD by herdr-app packaging | TBD |

- Each lookup is cached for the life of the process.
- "Can reach" is true for every `app:` key. Whether the press actually works
  shows only when it runs.

### 11.2 Client drivers

- `driver.register {agents}` makes the session the driver for those keys. A
  key matches if it is the agent's canonical key or one of its aliases.
- A client driver takes precedence over the built-in driver. Among clients,
  the most recently registered matching one wins.
- A client driver answers `driver.keys` (8.8) for `agent.keys`. One that does
  not know the request makes `agent.keys` fail with `unsupported`.
- Every host other than `app` (`herdr`, `nvim`, …) is reachable **only**
  through a client driver.

## 12. Constants

| Constant | Value |
|---|---|
| Round trip timeout (from the press returning; `AGENTS_BRIDGE_ROUND_TRIP_MS`) | 15 s |
| Deliver-to-Enter delay (from the editor command closing) | 150 ms |
| Delivery confirmation guard | 2 s |
| Daemon-to-client reply timeout (`driver.keys`: plus `gap_ms` per item) | 10 s |
| `agent.keys` limits: items / characters of a `text` | 64 / 1000 |
| `agent.keys` `gap_ms`: default / maximum | 50 ms / 1000 ms |
| Editor command: connect / answer | 500 ms / 10 s |
| Client start wait (4.4) | 3 s |
| First-byte timeout | 5 s |
| HTTP stream lifetime / session linger | 50 s / 10 s |
| Driver command timeout | 5 s |
| Idle exit | 10 min |
| History cap / prune age | 20 / 7 days |
| Max line or body | 4 MiB |
| Drafts flush delay | ≤ 1 s |

## 13. Conformance

An implementation conforms when all of these hold, on macOS, Linux and
Windows:

- [ ] The server binds only to 127.0.0.1. `bridge.json` is written after the
      bind and is 0600 on unix.
- [ ] A second `serve` exits 0 while the first holds the lock.
- [ ] A wrong token is refused on both protocols.
- [ ] Any HTTP request with an `Origin` header is refused, as is one with a
      foreign `Host`.
- [ ] A different major version at `hello` is refused and the connection
      closed.
- [ ] `draft.put` follows 6.2: equal text is idempotent, and a conflict
      carries the current text and revision.
- [ ] An alias and its host key share one draft, and events carry the
      canonical key.
- [ ] Two deliveries in a row arrive on consecutive editor calls.
- [ ] `agent.keys` follows 9.6: an invalid sequence presses nothing, two
      sequences for one agent never interleave, and a failed item stops the
      sequence with `data: {pressed}`.
- [ ] An expired delivery is in history and `expired` is emitted.
- [ ] `editor.open` goes only to the claimant while a claim is held.
- [ ] The editor command falls back within about 500 ms when no server is
      running.
- [ ] The editor command never runs itself through `$VISUAL` or `$EDITOR`.
- [ ] The editor command honours `/bin/sh` on unix and `cmd` on Windows.
- [ ] `bridge.json`'s `editor` value, run as `$EDITOR` through `/bin/sh` on
      unix and `cmd` on Windows, runs the editor command.
- [ ] Drafts survive a restart.
- [ ] JSON-lines and HTTP sessions receive identical events.

## Appendix A. Changes from the mdp prompt bridge

This specification replaces the bridge that lived inside the markdown viewer
daemon. It is not wire-compatible.

| Was | Now |
|---|---|
| Unix sockets `prompt.sock` and `ingest.sock`, in `~/.claude/markdown-preview/run` | One loopback TCP port, token in `bridge.json`, platform state dir |
| `MDP_RUN_DIR`, `MDP_FALLBACK_EDITOR` | `AGENTS_BRIDGE_DIR`, `AGENTS_BRIDGE_FALLBACK_EDITOR` |
| `daemon.json` | `bridge.json` |
| Stream at `/prompt/stream`, `/prompt/rpc` | `/v1/stream`, `/v1/rpc`, with a bearer token |
| `register {sessionId, pane, ops}` | `plugin.register {session, agent, ops}` |
| Hosts limited to `herdr`, `app`, `session` | Any host name; `app` built in; others need client drivers |
| Built-in drivers for `herdr` and herdr-app | herdr-app only |
| Press keys `ctrl-g`, `enter` | Abstract keys `editor`, `enter` |
| Fallback chain `MDP_FALLBACK_EDITOR`, `VISUAL`, `vi`, via `sh` | Adds `EDITOR`; `notepad` on Windows; runs through `cmd` on Windows |
| `poll` listed but not implemented | Removed |
| `box.dirty` recorded but never used | Removed |
| Bridge owned by the viewer daemon | Standalone; the viewer, KoalaVim and the Claude mod are all clients |
| No `shutdown`, no `status` | Added |
