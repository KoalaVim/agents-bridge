# Design

## Context

Phases 1–3 isolate OS-specific code behind small modules: `paths`, `lock`, detach in `server`, `fallback`, and CLI lookup in `herdr_app`. This phase fills in the `cfg(windows)` branches and adds a Windows CI leg. The behavioural contract for Windows is `specs/windows-platform`.

## Goals / Non-Goals

**Goals:**
- Every SPEC.md 13 conformance check runs in CI on all three OSes.

**Non-Goals:**
- An installer (MSI or winget). A zip with both `.exe` files is enough for now.
- Windows bundle locations for herdr-app, which wait for herdr-app's own packaging (SPEC.md 11.1 "TBD").

## Decisions

### Locking
Use `fs4`'s `try_lock_exclusive`, which maps to `LockFileEx` on Windows, so no separate code path is needed. The lock file is opened with share mode read/write, so `status` can still read the directory.

### Detach
Re-execute `serve` with `CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` and null stdio. The parent polls `bridge.json` as on unix.

### Console events
`SetConsoleCtrlHandler` signals a tokio `Notify`, which the shutdown path awaits alongside unix signals. For `CTRL_CLOSE_EVENT`, the handler blocks until shutdown completes, because Windows kills the process after the handler returns (about 5 s budget), and the drafts flush and `bridge.json` removal must happen first.

### cmd quoting
`std::process::Command` escapes arguments using MSVCRT rules, which breaks `cmd /s /c`. Use `CommandExt::raw_arg` to pass `/d /s /c "<cmd> "<file>""` verbatim. The candidate string is the user's own environment, so it is passed through as-is, like `sh -c` on unix.

### Lookup
On Windows, the `which`-style search iterates `PATH` × `PATHEXT` (default `.COM;.EXE;.BAT;.CMD`). Spawning a `.cmd`/`.bat` driver CLI goes through `cmd /c` implicitly (Rust does this for batch files, with its own escaping). Our arguments are fixed JSON and key names, so quoting risk is minimal.

## Risks / Trade-offs

- [The `CTRL_CLOSE_EVENT` time budget is short] → The final flush is a single small file write. Measure it in CI with a large `drafts.json`.
- [Antivirus delays spawning the editor command and pushes the 500 ms connect budget] → The connect timeout covers only the TCP connect, not process start. Document it if issues appear.
- [Claude Code on Windows may resolve `$EDITOR` differently] → Covered by a manual check task. Fix in docs or naming if needed.
