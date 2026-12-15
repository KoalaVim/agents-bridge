# Spec Delta

## Purpose

Defines the program an agent runs as its `$EDITOR`: how it identifies its agent, asks the bridge what to do with the prompt file, and falls back to a real editor so the editor key never hangs and never loses the prompt.

## ADDED Requirements

### Requirement: Editor mode selection
`agents-bridge editor <args…>` SHALL run the editor command. If the executable's file name contains `gedit`, the program SHALL run the editor command with all its arguments. The last argument SHALL be the file, and the rest SHALL be ignored.

#### Scenario: Name-selected mode
- **WHEN** the binary is invoked through a hardlink named `agents-bridge-gedit` with argument `/tmp/p.md`
- **THEN** it behaves as `agents-bridge editor /tmp/p.md`

#### Scenario: Extra arguments
- **WHEN** the editor command is invoked as `agents-bridge-gedit +12 /tmp/p.md`
- **THEN** it operates on `/tmp/p.md`

### Requirement: Caller key derivation
The editor command SHALL take its agent key from the first match of:
1. `AGENTS_BRIDGE_AGENT`, as is;
2. `HERDR_PANE_ID`, as `herdr:<id>`, plus `@$HERDR_SOCKET_PATH` when that is non-empty;
3. `HC_TERMINAL_ID`, as `app:<id>`, plus `@$HC_TERMINAL_SOCKET` when that is non-empty.

With none set, it SHALL go straight to the fallback editor.

#### Scenario: Herdr pane inside herdr-app
- **WHEN** both `HERDR_PANE_ID=p1` and `HC_TERMINAL_ID=t1` are set
- **THEN** the key is `herdr:p1`

#### Scenario: No key
- **WHEN** none of the three variables is set
- **THEN** the fallback editor runs without contacting the server

### Requirement: Talking to the server
The editor command SHALL make the file path absolute and read `bridge.json`. It SHALL connect to `127.0.0.1:<port>` within 500 ms, and send `hello` (role `editor-call`, name `agents-bridge-editor`, with the token) and `editor.call {agent, file}` together. It SHALL wait at most 10 s for the `editor.call` reply. It SHALL NOT start the server.

#### Scenario: No server
- **WHEN** no server is running and the editor command runs
- **THEN** the fallback editor starts within about 500 ms, and no server process is started

#### Scenario: Server hangs
- **WHEN** the server accepts the connection but never answers
- **THEN** the fallback editor starts after 10 s

### Requirement: Acting on the answer
On `write` the editor command SHALL overwrite the file with the text as UTF-8, then close its connection and exit 0. On `read` or `opened` it SHALL exit 0, leaving the file unchanged. On `fallback`, an error reply, a failed `hello`, a timeout or a connection failure it SHALL run the fallback editor.

#### Scenario: Write then close
- **WHEN** the answer is `{"write": "hello"}`
- **THEN** the file holds exactly `hello`, the connection is closed after the write completes, and the exit code is 0

### Requirement: Fallback editor chain
The fallback candidates SHALL be, in order: `$AGENTS_BRIDGE_FALLBACK_EDITOR`, `$VISUAL`, `$EDITOR`, then `vi`. A candidate SHALL be skipped if it is empty, or if the base name of its first word contains `agents-bridge`.

#### Scenario: EDITOR points back at us
- **WHEN** `VISUAL` is unset and `EDITOR=/usr/local/bin/agents-bridge-gedit`
- **THEN** that candidate is skipped and `vi` runs

### Requirement: Running a candidate
On unix a candidate SHALL run as `sh -c '<cmd> "$@"' sh <file>`, inheriting stdio and the environment, and the editor command SHALL wait for it. Its exit code SHALL be the editor's, or 128 if the editor was killed by a signal, including when the shell reports that as `128 + n`.

#### Scenario: Candidate with arguments
- **WHEN** `AGENTS_BRIDGE_FALLBACK_EDITOR="code -w"`
- **THEN** it runs `code -w <file>` and waits for it to exit

### Requirement: Not-found candidates
A candidate that exits 127 or cannot be spawned SHALL be treated as not found, and the next candidate SHALL be tried. If none runs, the command SHALL print `agents-bridge: no editor to fall back to; set AGENTS_BRIDGE_FALLBACK_EDITOR` to stderr and exit 1.

#### Scenario: Missing editor
- **WHEN** `AGENTS_BRIDGE_FALLBACK_EDITOR=nosuch-editor` and `VISUAL=nano`
- **THEN** `nano` runs

### Requirement: Gedit entry point shipped
Installation SHALL place `agents-bridge-gedit` next to `agents-bridge`, and `bridge.json`'s `editor` field SHALL hold its absolute path when it exists.

#### Scenario: Discovery names the entry point
- **WHEN** `agents-bridge-gedit` exists next to the server binary and the server starts
- **THEN** `bridge.json` has `editor` set to its absolute path
