## ADDED Requirements

### Requirement: Editor pane settings file
The server SHALL read optional editor pane settings from `config.json` in its state directory when it starts. The file's `editor_pane` object MAY set `direction`, one of `"right"` or `"down"`, and `size`, a number greater than 0 and less than 1 that is the editor pane's share of the agent's pane. A field that is absent SHALL take its default: `direction` `"right"`, `size` `0.5`. The settings SHALL be read only at start; a change takes effect on the next start.

#### Scenario: No settings file
- **WHEN** the server starts and `config.json` does not exist
- **THEN** the editor pane settings in effect are `direction` `"right"` and `size` `0.5`

#### Scenario: Settings given
- **WHEN** `config.json` holds `{"editor_pane": {"direction": "down", "size": 0.35}}` and the server starts
- **THEN** the settings in effect are `direction` `"down"` and `size` `0.35`

#### Scenario: One field given
- **WHEN** `config.json` holds `{"editor_pane": {"size": 0.4}}` and the server starts
- **THEN** the settings in effect are `direction` `"right"` and `size` `0.4`

### Requirement: Invalid settings fall back to defaults
The server SHALL start even when `config.json` is unreadable, is not valid JSON, or holds an invalid value. It SHALL use the default for each field it could not take, and SHALL log a warning to `bridge.log` naming the file and the problem. An invalid value is a `direction` other than `"right"` or `"down"`, or a `size` that is not a number greater than 0 and less than 1.

#### Scenario: Not JSON
- **WHEN** `config.json` holds text that is not JSON and the server starts
- **THEN** the server starts with `direction` `"right"` and `size` `0.5`
- **AND** `bridge.log` has a warning naming `config.json`

#### Scenario: Size out of range
- **WHEN** `config.json` holds `{"editor_pane": {"direction": "down", "size": 1.5}}` and the server starts
- **THEN** the settings in effect are `direction` `"down"` and `size` `0.5`
- **AND** `bridge.log` has a warning naming `size`

### Requirement: Settings published in bridge.json
The server SHALL write the editor pane settings in effect to `bridge.json` as an `editor_pane` object with `direction` and `size`, so editor clients can split a pane without reading `config.json`. Clients that do not know the field SHALL be unaffected.

#### Scenario: Published defaults
- **WHEN** the server starts with no `config.json`
- **THEN** `bridge.json` holds `"editor_pane": {"direction": "right", "size": 0.5}`

#### Scenario: Published settings
- **WHEN** the server starts with `config.json` setting `direction` `"down"` and `size` `0.35`
- **THEN** `bridge.json` holds `"editor_pane": {"direction": "down", "size": 0.35}`

### Requirement: Settings command
`agents-bridge config` SHALL print the editor pane settings that a server started now would use, and the path of the file they come from or that the defaults apply. It SHALL NOT start the server or need one running.

#### Scenario: Checking a setup
- **WHEN** `config.json` sets `size` `0.4` and the person runs `agents-bridge config`
- **THEN** it prints `direction` `right`, `size` `0.4` and the file's path, and exits 0
