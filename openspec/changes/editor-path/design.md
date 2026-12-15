# Design

## Context

This builds on `core-jsonl-bridge`: one state mutex, transport-independent sessions, and adapter choice that defers to "the next available adapter". The prior TypeScript `exchange.ts` and `drivers.ts` show the lane shape. Two behaviours change from SPEC.md as first drafted: the timeout starts after the press, and delivery is confirmed on close.

## Goals / Non-Goals

**Goals:**
- The editor command's worst-case latency stays bounded: about 500 ms with no server, and at most 10 s with a hung server.
- No double delivery, and no lost prompt, under concurrent editor calls.

**Non-Goals:**
- Windows editor launching and CLI lookup (`windows-support`).
- Built-in drivers for `herdr` or `nvim` hosts. Those come only through client drivers.

## Decisions

### Lane as a state-owned queue plus per-job oneshot
Each agent entry holds `lane: VecDeque<Job>` and `pending: Option<PendingJob>`. A job carries its kind (`Read` or `Deliver(text)`), a `oneshot::Sender<Result<..>>`, and a generation id. Promoting a job to pending happens under the mutex. The press and the timer run in a spawned task that holds only the agent key and generation. When the timer fires, it takes the lock and expires the job only if `pending.generation` still matches, so a late timer cannot expire a newer job.

### Timer starts after the press attempt
The promotion task first awaits the press (bounded by the 10 s daemon-request timeout for client drivers, or 5 s per CLI for herdr-app). It then arms a 2 s `sleep`. Done this way, a slow press no longer expires a working round trip.
- *Alternative:* a fixed 2 s timer plus a longer one when a press is in flight. That is more complex, and still wrong for a press that takes longer than the timer.

### Delivery confirmed on close
Answering `write` moves the job into an "awaiting close" state tied to the editor-call session id. The session's close hook (EOF on JSON lines) confirms the delivery. A 2 s guard timer confirms it anyway if the command never closes. The editor command writes the file, `fsync`s it, then drops the socket. Submit's 150 ms Enter delay is measured from confirmation.
- *Alternative:* an explicit `editor.done` request from the command. Close is implicit and needs no new op, and a crashed command still closes the socket.

### Editor command is synchronous, without tokio
`editor_cmd.rs` uses `std::net::TcpStream::connect_timeout(500ms)`, `set_read_timeout(10s)`, and line-buffered reads until the reply whose id matches `editor.call`. This keeps the startup cost low and the failure modes simple. Any error goes to `fallback.rs`.

### Name-based mode switch
*Superseded:* an `agents-bridge-gedit` name once selected editor mode, so Claude Code would treat the editor as a GUI editor and keep the conversation on screen. It was removed. The editor command already releases the agent at once (`opened` exits as soon as an editor client has the prompt), so the agent is never frozen during an edit. `$EDITOR` is now `<path> editor`, and `bridge.json`'s `editor` field carries that value.

### Driver trait
`trait Driver { fn reaches(&self, key) -> bool; async fn press(&self, key, Key) -> Result<()> }`. Implementations: `ClientDriver(session_id)` (sends `driver.press`) and `HerdrAppDriver`. Resolution happens under the lock: newest matching client first, then built-in for `app:`. The press itself happens after the lock is released. `herdr_app` uses `tokio::process::Command` with `kill_on_drop` and a 5 s `timeout`, and `OnceLock` caches for the lookups.

### The `ops` value for the editor path
Ops are computed on read: plugin first, then `"editor"` if editor seen and reachable, else `null`. Ops-changed events fire on driver register, change or leave, and on the first editor call, after the answer is sent.

## Risks / Trade-offs

- [The agent re-reads the file later than close + 150 ms] → The delay is a single constant. Make it overridable by an env var for diagnosis, and revisit with real measurements.
- [The close guard (2 s) confirms a delivery whose command crashed before writing] → The text is in history (`fill` and `expired` paths), and the draft is unchanged on a failed submit only if Enter also fails. Accepted: the invariant "never lose the prompt" holds through history.
- [`current_exe` resolves symlinks on Linux (`/proc/self/exe`)] → Also check `argv[0]`. Document that hardlinks or copies are preferred.
- [An agent that does not split `$EDITOR` on whitespace cannot run `<path> editor`] → git, and Claude Code in the manual check, run it through a shell. Such an agent can use a one-line wrapper script.
