# agents-bridge

A loopback JSON-lines server that holds one **draft prompt** per coding agent
and shares it among clients: agent plugins, editors and UIs. Any client can
read or edit the draft, and ask the agent to fill, submit or steer with it.
Drafts survive restarts; the bridge only ever listens on `127.0.0.1` and
requires a token.

Status: phase 3 (server, drafts, JSON-lines protocol, plugin path, editor
path with the `agents-bridge editor` command, client drivers, the
built-in herdr-app driver, and the HTTP transport for clients that can only
speak HTTP). It runs on macOS, Linux and Windows; releases are zip files
with both executables.

The full protocol is in [SPEC.md](SPEC.md).

## Build

```sh
cargo build --release        # binary: target/release/agents-bridge
```

## Run

```sh
agents-bridge serve            # run in the foreground
agents-bridge serve --detach   # start in the background, return once it is up
agents-bridge status           # "running: pid ..., port ..." (exit 0) or "not running" (exit 1)
agents-bridge stop             # ask the server to exit
```

To install the binary together with its `$EDITOR` entry point:

```sh
make install                            # builds, installs into ~/.local/bin
make install PREFIX=/usr/local          # or elsewhere
```

`make install` runs `scripts/install.sh`, which you can also call directly:

```sh
scripts/install.sh                      # builds, installs into ~/.local/bin
scripts/install.sh --prefix /usr/local  # or elsewhere
scripts/install.sh --bin path/to/agents-bridge   # install a prebuilt binary
```

This puts `agents-bridge` in the prefix's `bin`, and prints the `$EDITOR`
value to use (`<path>/agents-bridge editor`). The server also writes that
value in `bridge.json`'s `editor` field, so clients can read it.

To make a release zip (`agents-bridge-<version>-<target>.zip`) from a built
binary, and to check it:

```sh
scripts/package.sh [--bin PATH] [--out DIR] [--target TRIPLE]   # unix; default out dir: dist
scripts/verify-package.sh dist/agents-bridge-<version>-<target>.zip
```

```powershell
scripts\package.ps1 [-Bin PATH] [-Out DIR] [-Target TRIPLE]     # Windows
scripts\verify-package.ps1 -Zip dist\agents-bridge-<version>-<target>.zip
```

The zip holds `agents-bridge` (`agents-bridge.exe` on Windows).
The verify scripts unpack it, run `status` against an empty state dir and run
the editor command with no server. The release workflow (tags `v*`) does this
on all three systems and attaches the zips to the GitHub release.

## Windows setup

1. Unzip `agents-bridge.exe` into a folder, e.g. `%LOCALAPPDATA%\Programs\agents-bridge`, and add that
   folder to `PATH`.
2. Set `EDITOR` to `"<full path of agents-bridge.exe>" editor`, so agents
   run the editor command on Ctrl-G. The quotes keep a path with spaces in
   one piece. In PowerShell:

   ```powershell
   [Environment]::SetEnvironmentVariable("EDITOR", '"' + "$env:LOCALAPPDATA\Programs\agents-bridge\agents-bridge.exe" + '" editor', "User")
   ```

   Open a new terminal afterwards.
3. Set `AGENTS_BRIDGE_FALLBACK_EDITOR` to the editor Ctrl-G should open when
   the bridge does not take over, e.g. `code -w` or `notepad`.

The fallback editor runs through `cmd /d /s /c "<command> "<file>""`, with the
terminal's stdio, and the editor command waits for it. With no fallback,
`VISUAL` or `EDITOR` set, it runs `notepad`. If a command is not found (`cmd`
exits 9009) or cannot start, the next candidate is tried.

`agents-bridge serve --detach` starts a background process with no console
window. A foreground `serve` shuts down cleanly (drafts saved, `bridge.json`
removed) on Ctrl-C, Ctrl-Break and when its console window is closed.

Not yet checked: how Claude Code on Windows resolves `$EDITOR`. A manual check
is pending; if Ctrl-G does not run `agents-bridge.exe editor`, please report it.

The server is single-instance per state dir. It exits by itself after 10
minutes with no clients and no requests.

## State dir and `bridge.json`

State lives in `$AGENTS_BRIDGE_DIR` if set, otherwise:

- Linux: `$XDG_STATE_HOME/agents-bridge`, else `~/.local/state/agents-bridge`
- macOS: `~/Library/Application Support/agents-bridge`
- Windows: `%LOCALAPPDATA%\agents-bridge`

On unix the directory is created `0700` and its files `0600`. On Windows the
access list inherited from your profile is kept and never widened. It holds `drafts.json`
(persisted drafts), the lock file, and `bridge.json`, which clients read to
find the server:

```json
{"pid":1234,"port":51234,"token":"<43 chars base64url>","version":"0.1.0","protocol":{"major":1,"minor":1}}
```

The token is new on every start. `bridge.json` exists only while a server is
running.

The server also writes `bridge.log` in the state dir (one line per event, UTC
timestamps with milliseconds; at about 1 MiB it rotates to `bridge.log.1`). It
shows who started the server (the launcher's pid and command line), each
`hello`, failed requests and the steps of every editor round trip. Set
`AGENTS_BRIDGE_LOG=off|error|warn|info|debug` (default `info`) for the level; `debug`
adds every request and draft change. Tokens and draft texts are never logged.

### Prompt editor pane layout

An editor client that opens the prompt in a pane beside the agent (for example
KoalaVim's `kv --edit-prompt`) reads where to split from `bridge.json`'s
`editor_pane`. To change it, write `config.json` in the state dir:

```json
{"editor_pane": {"direction": "down", "size": 0.35}}
```

`direction` is `"right"` (default) or `"down"`; `size` is the editor's share of
the agent's pane, above 0 and below 1 (default `0.5`). The file is read when
the server starts, so apply a change with `agents-bridge stop`; the next client
starts the server again. A bad value falls back to its default and logs a
warning in `bridge.log`. `agents-bridge config` prints the values a server
started now would use and the file they come from (or `defaults`).

After a Ctrl-G press the bridge waits 15 s for the agent to run the editor
command (some agents are that slow on their first press). Set
`AGENTS_BRIDGE_ROUND_TRIP_MS` (milliseconds) before the server starts to change
it. Session ids look like `s<pid>-<n>`, so they differ between server runs.

## Protocol quick start (plugin client)

Messages are one JSON object per line, in both directions. Requests are
`{"t":"req","id":...,"op":"...","args":{...}}`, replies are
`{"t":"res","id":...,"ok":true,"result":{...}}` (or `"ok":false,"error":{"code","message"}`),
and events are `{"t":"evt","ev":"...","agent":"<canonical key>","data":{...}}`.
Lines marked `>` are client to server, `<` are server to client.

Read `port` and `token` from `bridge.json`, connect to `127.0.0.1:<port>`.
The first message must be `hello` with the token.

A plugin client (the thing living inside an agent's UI):

```
> {"t":"req","id":1,"op":"hello","args":{"version":{"major":1,"minor":0},"role":"plugin","name":"my-plugin","token":"<token>"}}
< {"t":"res","id":1,"ok":true,"result":{"version":{"major":1,"minor":1},"session":"<session id>"}}
> {"t":"req","id":2,"op":"plugin.register","args":{"agent":"app:t1","session":"session:s1","ops":["read","fill","submit","steer"]}}
< {"t":"res","id":2,"ok":true,"result":{"agent":"app:t1"}}
> {"t":"req","id":3,"op":"subscribe","args":{"agent":"app:t1"}}
< {"t":"res","id":3,"ok":true,"result":{"claims":{}}}
```

`agent` is the canonical key (`app:t1`); `session` is an alias for it, so
clients that only know `session:s1` reach the same draft. `ops` lists what the
plugin can do.

When some client asks the bridge to read the agent's input box, the daemon
sends the plugin a request (daemon ids are strings), and the plugin answers
with the same id:

```
< {"t":"req","id":"d1","op":"read","args":{"agent":"app:t1"}}
> {"t":"res","id":"d1","ok":true,"result":{"text":"what is in the box"}}
```

`fill`, `submit` and `steer` arrive the same way with `args {agent, text}`;
the plugin replies `{"applied":true}` (or `{"applied":false,"reason":"..."}`)
as soon as the text is accepted. The plugin must answer within 10 seconds.

Because the plugin subscribed to `app:t1`, it also receives a `draft.changed`
event whenever the draft changes (including the ui's `draft.put` below);
clients must tolerate events interleaved with replies.

A `ui` client (the user's side) edits the draft and triggers the agent:

```
> {"t":"req","id":1,"op":"hello","args":{"version":{"major":1,"minor":0},"role":"ui","name":"my-ui","token":"<token>"}}
< {"t":"res","id":1,"ok":true,"result":{"version":{"major":1,"minor":1},"session":"<session id>"}}
> {"t":"req","id":2,"op":"draft.get","args":{"agent":"session:s1"}}
< {"t":"res","id":2,"ok":true,"result":{"agent":"app:t1","text":"","rev":0,"ops":{"read":"plugin","fill":"plugin","submit":"plugin","steer":"plugin"}}}
> {"t":"req","id":3,"op":"draft.put","args":{"agent":"app:t1","text":"fix the bug","base":0}}
< {"t":"res","id":3,"ok":true,"result":{"text":"fix the bug","rev":1}}
> {"t":"req","id":4,"op":"agent.submit","args":{"agent":"app:t1"}}
```

`draft.put` needs the `base` revision you last saw; a stale `base` fails with
`conflict` and the current draft (pass `"force":true` to overwrite). On
`agent.submit` the plugin receives, and the ui then gets its reply:

```
< {"t":"req","id":"d1","op":"submit","args":{"agent":"app:t1","text":"fix the bug"}}
> {"t":"res","id":"d1","ok":true,"result":{"applied":true}}
< {"t":"res","id":4,"ok":true,"result":{"text":"","rev":2}}
```

A successful submit clears the draft and bumps `rev`. Subscribers of the
agent (by either key) also get
`{"t":"evt","ev":"draft.changed","agent":"app:t1","data":{"text":"","rev":2,"ops":{...},"by":"my-ui"}}`.

## HTTP clients

Clients that can only speak HTTP (a fetch-only backend, a sandboxed plugin
host) use the same protocol over two routes on the same port:

| Route | Use |
|---|---|
| `GET /v1/stream?client=<id>` | NDJSON stream of events and daemon requests, one message per line. Ends after 50 s; reconnect. |
| `POST /v1/rpc?client=<id>` | One message per body. A `req` gets its `res` as the body; a `res` (your answer to a daemon request) gets `{"ok":true}`. |

Every request needs `Authorization: Bearer <token>` and a `Host` of
`127.0.0.1:<port>` or `localhost:<port>`. Any request with an `Origin`
header is refused (403): browsers cannot use the bridge directly; a web UI
talks to it through its own backend. The client id (`[A-Za-z0-9_.:-]`, 1 to
128 chars) names your session; pick one and reuse it for the stream and the
posts.

The flow:

1. Open the stream first. It is accepted before `hello`, but nothing is sent
   on it until `hello` succeeds.
2. POST `hello`. Over HTTP `args.token` may be left out (the Bearer header
   already carries it).
3. POST requests as needed (`subscribe`, `draft.put`, ...). Events and daemon
   requests arrive on the stream; answer a daemon request by POSTing its
   `res`.
4. When the stream ends (every 50 s, or on any error), open it again with
   the same client id. Messages that arrive in between are queued and
   delivered first on the next stream.

The session ends 10 s after its last stream closed and its last POST was
answered (a POST still waiting for its reply keeps it alive). After that the
client id starts a new session, which needs `hello` again.

With `curl` (a PowerShell variant follows), in two terminals:

```sh
PORT=$(jq -r .port "$AGENTS_BRIDGE_DIR/bridge.json")   # or your platform's state dir
TOKEN=$(jq -r .token "$AGENTS_BRIDGE_DIR/bridge.json")
H=(-H "Authorization: Bearer $TOKEN")

# terminal 1: the stream, reopened whenever it ends
while true; do curl -sN "${H[@]}" "http://127.0.0.1:$PORT/v1/stream?client=my-ui"; done

# terminal 2: hello, subscribe, write the draft
curl -s "${H[@]}" "http://127.0.0.1:$PORT/v1/rpc?client=my-ui" \
  -d '{"t":"req","id":1,"op":"hello","args":{"version":{"major":1,"minor":0},"role":"ui","name":"my-ui"}}'
curl -s "${H[@]}" "http://127.0.0.1:$PORT/v1/rpc?client=my-ui" \
  -d '{"t":"req","id":2,"op":"subscribe","args":{"agent":"app:t1"}}'
curl -s "${H[@]}" "http://127.0.0.1:$PORT/v1/rpc?client=my-ui" \
  -d '{"t":"req","id":3,"op":"draft.put","args":{"agent":"app:t1","text":"fix the bug","base":0}}'
```

Each POST prints its `res`, for example
`{"id":3,"ok":true,"result":{"rev":1,"text":"fix the bug"},"t":"res"}` (key
order is not significant), and terminal 1 prints
`{"agent":"app:t1","data":{"by":"my-ui","ops":{...},"rev":1,"text":"fix the bug"},"ev":"draft.changed","t":"evt"}`. Status codes: 401 (token), 403
(`Origin` or `Host`), 404 (other paths), 400 (bad client id or a body that
is not JSON), 413 (body over 4 MiB).

In PowerShell (5.1 or 7), also in two windows; run the first four lines in
both. The default state dir is `$env:LOCALAPPDATA\agents-bridge`:

```powershell
$d = Get-Content "$env:LOCALAPPDATA\agents-bridge\bridge.json" | ConvertFrom-Json   # or $env:AGENTS_BRIDGE_DIR
$port = $d.port
$h = @{ Authorization = "Bearer $($d.token)" }
$rpc = "http://127.0.0.1:$port/v1/rpc?client=my-ui"

# window 1: the stream, reopened whenever it ends (curl.exe, not the curl alias)
while ($true) { curl.exe -sN -H "Authorization: Bearer $($d.token)" "http://127.0.0.1:$port/v1/stream?client=my-ui" }

# window 2: hello, subscribe, write the draft (single-quoted JSON bodies)
Invoke-RestMethod -Method Post -Uri $rpc -Headers $h -ContentType application/json -Body '{"t":"req","id":1,"op":"hello","args":{"version":{"major":1,"minor":0},"role":"ui","name":"my-ui"}}'
Invoke-RestMethod -Method Post -Uri $rpc -Headers $h -ContentType application/json -Body '{"t":"req","id":2,"op":"subscribe","args":{"agent":"app:t1"}}'
Invoke-RestMethod -Method Post -Uri $rpc -Headers $h -ContentType application/json -Body '{"t":"req","id":3,"op":"draft.put","args":{"agent":"app:t1","text":"fix the bug","base":0}}'
```

`Invoke-RestMethod` prints each `res` as an object; pipe it to
`ConvertTo-Json -Depth 10` to see the JSON.

## Editor path: agents without a plugin

Agents such as Claude Code and Codex have no plugin, but they open the
prompt in `$EDITOR` when you press **Ctrl-G**. Point that at
`agents-bridge editor` and the bridge can read, fill and submit their prompt
box by pressing Ctrl-G itself and swapping text through the prompt file.

```sh
# in the shell that starts the agent (e.g. ~/.zshrc)
export EDITOR="$HOME/.local/bin/agents-bridge editor"
export AGENTS_BRIDGE_FALLBACK_EDITOR="nvim"   # what Ctrl-G opens when the bridge doesn't take it
claude        # Claude Code: Ctrl-G edits the prompt in $EDITOR (or $VISUAL)
codex         # Codex: likewise; set VISUAL instead if your setup prefers it
```

`agents-bridge editor <file>` asks the running server what to do with the file and otherwise runs a real editor:

- **The agent's key** comes from `AGENTS_BRIDGE_AGENT`, else
  `HERDR_PANE_ID` (`herdr:<id>[@$HERDR_SOCKET_PATH]`), else `HC_TERMINAL_ID`
  (`app:<id>[@$HC_TERMINAL_SOCKET]`). Outside herdr and herdr-app, set
  `AGENTS_BRIDGE_AGENT` yourself, e.g. `AGENTS_BRIDGE_AGENT=term:work claude`.
- **No server, no key, or no answer** (500 ms to connect, 10 s to answer):
  it runs the first of `$AGENTS_BRIDGE_FALLBACK_EDITOR`, `$VISUAL`, `$EDITOR`,
  `vi` through `/bin/sh` (on Windows: `notepad` through `cmd`, see
  [Windows setup](#windows-setup)), skipping anything that points back at
  `agents-bridge`. It never starts the server.
- It releases the agent at once. When an editor client (Neovim) takes the
  prompt, the command answers `opened` and exits without waiting for the
  edit, so the agent is never left frozen while a person edits the prompt
  elsewhere. The edited text goes back later as a fill.

The bridge only uses the editor path for an agent once the agent has run the
editor command at least once (press Ctrl-G yourself once), and only when a
**driver** can press keys in the agent's terminal:

- `app:` agents (herdr-app terminals) are reached by the built-in driver,
  which runs `herdr-app do terminal.send_key` and falls back to `hc keys`.
- Every other host (`herdr:`, `nvim:`, `term:` ...) needs a **client driver**.

`agent.ops` reports `"editor"` for read, fill and submit when the editor path
is usable; `agent.fill` on an editor-seen agent with no driver fails with
`no_driver`. Steer has no editor path.

### Pressing keys: `agent.keys` (protocol 1.1)

A client can press a short sequence in an agent's terminal, for example to
answer a permission prompt or reject a plan. `hello` reports the bridge's
version; `agent.keys` exists from `{major: 1, minor: 1}`.

```
> {"t":"req","id":5,"op":"agent.keys","args":{"agent":"app:t1","keys":[{"key":"3"},{"text":"split step 3"},{"key":"enter"}]}}
< {"t":"res","id":5,"ok":true,"result":{}}
```

- Each item is `{key}` or `{text}`. A `key` is `up`, `down`, `left`, `right`,
  `enter`, `tab`, `backtab` (Shift+Tab; protocol 1.2), `escape`, `space`,
  `backspace` or a digit `0`-`9`. A `text`
  is typed literally (no Enter: send `{key:"enter"}` as its own item), up to
  1000 characters, with no control characters. At most 64 items.
- `gap_ms` (0-1000, default 50) is the pause between items.
- The sequence runs alone in the agent's lane, after any editor round trip
  that is pending, so it can start up to 15 s late.
- It goes through the agent's driver: a client driver gets
  `driver.keys {agent, keys, gap_ms}` (reply `{}`; a driver that does not know
  it makes the op fail with `unsupported`), and the built-in driver uses
  `herdr-app do terminal.send_key` / `terminal.send_text`, falling back to
  `hc keys` item by item (the fallback types ASCII text only).
- Errors: `bad_request` (invalid sequence, nothing pressed), `no_driver`,
  `unsupported`, and `unavailable` with `data: {pressed}` when an item failed:
  the sequence stops there.
- The bridge cannot see the screen. Send short sequences and read the screen
  between them, so keys never land on the wrong dialog.
- `bridge.log` records each sequence (agent, route, item count, outcome) and
  never its keys or text.

### Client drivers (e.g. Neovim hosting the agent in a terminal buffer)

A client that can type into the agent's terminal registers as its driver and
answers key presses. Keys may be aliases (`session:<id>`); the newest
registration wins, and it beats the built-in driver.

```
> {"t":"req","id":1,"op":"hello","args":{"version":{"major":1,"minor":0},"role":"driver","name":"nvim","token":"<token>"}}
> {"t":"req","id":2,"op":"driver.register","args":{"agents":["nvim:1"]}}
< {"t":"res","id":2,"ok":true,"result":{}}
< {"t":"req","id":"d1","op":"driver.press","args":{"agent":"nvim:1","key":"editor"}}
> {"t":"res","id":"d1","ok":true,"result":{}}
```

`key` is `"editor"` (send Ctrl-G) or `"enter"` (send the prompt). A driver
that can also answer `driver.keys {agent, keys, gap_ms}` (see `agent.keys`
above) presses its items in order and replies `{}`; without it, `agent.keys`
fails with `unsupported`. Reply
within 10 s; an error reply (`{"code":"unavailable",...}`) is passed through
to the caller. `driver.register` replaces the session's whole set (send
`[]` to stop driving); closing the connection removes it.

To receive the prompt when the person presses Ctrl-G, an editor client
claims the agent (`editor.claim {agent}`) or subscribes with role `editor`.
It then gets `{"ev":"editor.open","data":{"text":...,"rev":...}}` and the
agent's editor command exits at once. This needs a fill path (a plugin or
a driver), so the text can be sent back with `agent.fill` or `agent.submit`.

### Runnable example (Python 3, no dependencies)

This script plays both roles against a running server (start one with
`agents-bridge serve --detach` first) and prints every line it sends and
receives:

```python
import json, os, socket, sys

state = os.environ.get("AGENTS_BRIDGE_DIR") or sys.argv[1]
disc = json.load(open(os.path.join(state, "bridge.json")))

class C:
    def __init__(self, role, name):
        self.s = socket.create_connection(("127.0.0.1", disc["port"]))
        self.f = self.s.makefile("rw", newline="\n")
        self.n = 0
        self.name = name
        self.req("hello", {"version": {"major": 1, "minor": 0}, "role": role,
                           "name": name, "token": disc["token"]})
    def send(self, m):
        print(f"[{self.name}] >", json.dumps(m)); self.f.write(json.dumps(m) + "\n"); self.f.flush()
    def recv(self):
        m = json.loads(self.f.readline()); print(f"[{self.name}] <", json.dumps(m)); return m
    def req(self, op, args):
        self.n += 1; self.send({"t": "req", "id": self.n, "op": op, "args": args})
        return self.recv()

plugin = C("plugin", "my-plugin")
plugin.req("plugin.register", {"agent": "app:t1", "session": "session:s1",
                               "ops": ["read", "fill", "submit", "steer"]})
plugin.req("subscribe", {"agent": "app:t1"})

ui = C("ui", "my-ui")
ui.req("draft.get", {"agent": "session:s1"})
ui.req("draft.put", {"agent": "app:t1", "text": "fix the bug", "base": 0})
ui.n += 1; ui.send({"t": "req", "id": ui.n, "op": "agent.submit", "args": {"agent": "app:t1"}})

d = plugin.recv()                      # the daemon's submit request
while d.get("t") != "req":             # skip draft.changed events
    d = plugin.recv()
plugin.send({"t": "res", "id": d["id"], "ok": True, "result": {"applied": True}})
while ui.recv().get("t") != "res":     # skip events until the submit reply
    pass
```

Run it with `python3 example.py` (reads `$AGENTS_BRIDGE_DIR`, or pass the
state dir as the first argument). You can also poke at the server by hand:
`nc 127.0.0.1 <port>` and paste lines from the sections above.
