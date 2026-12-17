## 1. Settings

- [x] 1.1 Add `EditorPane { direction, size }` with defaults `right`/`0.5` and a loader for `<dir>/config.json` in `src/config.rs`: missing file means defaults; unreadable, non-JSON or invalid fields fall back per field and return warnings
- [x] 1.2 Unit tests: no file, full settings, one field, not JSON, bad direction, size 0, size 1, size 1.5, size as a string

## 2. Publish

- [x] 2.1 Add `editor_pane` to `Discovery` in `src/discovery.rs` (serde default when absent, so an old `bridge.json` still parses)
- [x] 2.2 Load the settings in `src/server.rs` before writing `bridge.json`, log each warning to `bridge.log`, and write `editor_pane`
- [x] 2.3 Integration test: start a server with a `config.json` in its dir and check `bridge.json`'s `editor_pane`; and with a bad file, check the defaults and the log warning

## 3. Command

- [x] 3.1 Add `agents-bridge config` in `src/main.rs`: print direction, size and the source (file path or "defaults"), exit 0, never start the server
- [x] 3.2 Test the command's output with and without a file

## 4. Docs

- [x] 4.1 SPEC.md: `config.json` in 4.2, `editor_pane` in 4.3, and a new section for the settings (defaults, validation, read at start)
- [x] 4.2 README.md: setting the prompt editor pane's layout, and restarting the server to apply it
