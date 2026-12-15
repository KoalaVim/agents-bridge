# Proposal

## Why

SPEC.md's conformance list must hold on macOS, Linux and Windows. Phases 1–3 build and test on unix only. This phase makes the bridge, the editor command and the herdr-app driver work on Windows, and runs the full conformance list on all three OSes in CI.

## What Changes

- State dir `%LOCALAPPDATA%\agents-bridge`, with the access list left as inherited (never widened).
- Single-instance lock and detached start on Windows (a background process with no console, detached from the parent).
- Shutdown on console close and Ctrl-C/Ctrl-Break events.
- Editor command:
  - mode selection by `agents-bridge-gedit.exe`;
  - fallback editors run through `cmd /d /s /c "<cmd> "<file>""`;
  - `notepad` as the OS default;
  - exit 9009 or a failed spawn treated as "not found".
- herdr-app driver: CLI lookup through `PATH` and `PATHEXT`. The Windows bundle locations are added once herdr-app packaging defines them.
- Packaging ships `agents-bridge-gedit.exe` next to `agents-bridge.exe`.
- CI matrix of macOS, Linux and Windows, running the SPEC.md 13 conformance checks.

## Capabilities

### New Capabilities
- `windows-platform`: Windows-specific behaviour of the server lifecycle, the editor command and the drivers.

### Modified Capabilities
<!-- None. The platform-neutral requirements in server-lifecycle, editor-command and drivers stay as they are; the Windows behaviour is added in its own capability. -->

## Impact

- `cfg(windows)` code in `paths.rs`, `lock.rs`, `server.rs` (detach, console events), `fallback.rs` and `drivers/herdr_app.rs`.
- Dependencies: `windows-sys` (console control handler, process creation flags).
- Release artifacts for Windows (zip with both `.exe` names).
- Depends on `core-jsonl-bridge`, `editor-path` and `http-transport` being archived.
