# Spec Delta

## Purpose

Defines how agents-bridge behaves on Windows: where it keeps state, how it stays single-instance and detaches, how the editor command launches fallback editors, and how it finds the herdr-app CLIs.

## ADDED Requirements

### Requirement: Windows state dir
On Windows, when `AGENTS_BRIDGE_DIR` is unset or empty, the state dir SHALL be `%LOCALAPPDATA%\agents-bridge`. The bridge SHALL NOT widen the access list of the dir or its files.

#### Scenario: Default location
- **WHEN** `serve` starts on Windows with no override
- **THEN** `bridge.json` is written under `%LOCALAPPDATA%\agents-bridge` with inherited permissions

### Requirement: Windows single instance
On Windows the exclusive lock on `bridge.lock` SHALL prevent a second server exactly as on unix. A second `serve` SHALL exit 0.

#### Scenario: Second serve on Windows
- **WHEN** a server is running on Windows and a second `serve` starts
- **THEN** the second process exits 0

### Requirement: Windows detach
`serve --detach` on Windows SHALL start the server with no console window, not attached to the launching console, and return once `bridge.json` is written or after 3 s.

#### Scenario: Close the terminal
- **WHEN** `serve --detach` runs in a terminal window and that window is then closed
- **THEN** the server keeps running

### Requirement: Windows shutdown events
A server attached to a console SHALL run the shutdown sequence on Ctrl-C, Ctrl-Break and console close events.

#### Scenario: Console close
- **WHEN** a foreground `serve` runs in a console and the console window is closed
- **THEN** `bridge.json` is removed

### Requirement: Windows editor command
On Windows the editor command SHALL be `agents-bridge.exe editor`, and packaging SHALL ship `agents-bridge.exe` alone. Run through `cmd`, `bridge.json`'s `editor` value SHALL run the editor command, including when the binary's path contains spaces.

#### Scenario: Path with spaces
- **WHEN** the server runs from `C:\Program Files\ab\agents-bridge.exe`
- **THEN** `bridge.json`'s `editor` is `"C:\Program Files\ab\agents-bridge.exe" editor`, and running it through `cmd` with a file appended runs the editor command

### Requirement: Windows fallback editor
On Windows the OS default fallback SHALL be `notepad`. Candidates SHALL run as `cmd /d /s /c "<cmd> "<file>""`, inheriting stdio and the environment, and the editor command SHALL wait for them. A command word that `cmd` cannot resolve (built-in, existing path, or the current dir or `PATH` with `PATHEXT`), exit 9009, or a failed spawn SHALL mean "not found".

#### Scenario: Default to notepad
- **WHEN** no fallback, `VISUAL` or `EDITOR` variable is set on Windows
- **THEN** `notepad` opens the file, and the command waits for it to close

#### Scenario: Not found
- **WHEN** `AGENTS_BRIDGE_FALLBACK_EDITOR=nosuch` on Windows
- **THEN** `nosuch` is treated as not found, and the next candidate is tried

#### Scenario: Path with spaces
- **WHEN** the prompt file is `C:\Users\A B\p.md` and the candidate is `code -w`
- **THEN** the editor receives the full path as one argument

### Requirement: Windows CLI lookup
On Windows the herdr-app driver SHALL search `PATH` using `PATHEXT` extensions for `herdr-app` and `hc`, then any Windows bundle locations herdr-app packaging defines.

#### Scenario: PATHEXT
- **WHEN** `herdr-app.cmd` is on `PATH` and `PATHEXT` includes `.CMD`
- **THEN** the driver finds and runs it
