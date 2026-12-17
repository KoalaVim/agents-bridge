//! Runtime configuration: the state dir and every timeout (SPEC.md 12).
//!
//! Timeouts have SPEC defaults. Tests can shorten them through environment
//! variables (`AGENTS_BRIDGE_TEST_*`, in milliseconds); these are test knobs,
//! not part of the public surface. The one public knob is
//! `AGENTS_BRIDGE_ROUND_TRIP_MS` (SPEC.md 10.1).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    /// State dir (SPEC.md 4.1).
    pub dir: PathBuf,
    /// Idle exit (10 min).
    pub idle_exit: Duration,
    /// First-byte timeout on a new connection (5 s).
    pub first_byte_timeout: Duration,
    /// Daemon-to-client reply timeout (10 s).
    pub reply_timeout: Duration,
    /// Max delay between a draft change and the `drafts.json` write (<= 1 s).
    pub flush_delay: Duration,
    /// Entries untouched for this long are dropped on load (7 days).
    pub prune_age: Duration,
    /// Editor round trip timeout, from the press attempt returning (15 s).
    pub round_trip: Duration,
    /// Delivery confirmation guard after a `write` answer (2 s).
    pub confirm_guard: Duration,
    /// Deliver-to-Enter delay on editor-path submit (150 ms).
    pub enter_delay: Duration,
    /// Timeout per built-in driver CLI command (5 s).
    pub driver_cmd_timeout: Duration,
    /// HTTP stream lifetime: the server ends `GET /v1/stream` after this (50 s).
    pub stream_lifetime: Duration,
    /// HTTP session linger after its last stream closed and last POST was
    /// answered (10 s).
    pub http_linger: Duration,
    /// Test-only: root under which the herdr-app bundle locations are looked
    /// up (instead of `/` and `$HOME`), so tests never find a real install.
    pub bundle_root: Option<PathBuf>,
}

pub const IDLE_EXIT: Duration = Duration::from_secs(10 * 60);
pub const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(5);
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
pub const FLUSH_DELAY: Duration = Duration::from_millis(500);
pub const PRUNE_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const ROUND_TRIP: Duration = Duration::from_secs(15);
pub const CONFIRM_GUARD: Duration = Duration::from_secs(2);
pub const ENTER_DELAY: Duration = Duration::from_millis(150);
pub const DRIVER_CMD_TIMEOUT: Duration = Duration::from_secs(5);
pub const STREAM_LIFETIME: Duration = Duration::from_secs(50);
pub const HTTP_LINGER: Duration = Duration::from_secs(10);
/// Editor command: connect timeout (SPEC.md 10.4).
pub const EDITOR_CONNECT: Duration = Duration::from_millis(500);
/// Editor command: wait for the `editor.call` reply (SPEC.md 10.4).
/// Tests may shorten it with `AGENTS_BRIDGE_TEST_EDITOR_WAIT_MS`.
pub const EDITOR_WAIT: Duration = Duration::from_secs(10);
/// Max line (JSON lines) or body (HTTP) size: 4 MiB.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// How long `serve --detach` and clients wait for the server to appear.
pub const START_WAIT: Duration = Duration::from_secs(3);

pub fn env_ms(name: &str) -> Option<Duration> {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis)
}

impl Config {
    /// Config with SPEC defaults for the given state dir.
    pub fn with_dir(dir: PathBuf) -> Self {
        Config {
            dir,
            idle_exit: IDLE_EXIT,
            first_byte_timeout: FIRST_BYTE_TIMEOUT,
            reply_timeout: REPLY_TIMEOUT,
            flush_delay: FLUSH_DELAY,
            prune_age: PRUNE_AGE,
            round_trip: ROUND_TRIP,
            confirm_guard: CONFIRM_GUARD,
            enter_delay: ENTER_DELAY,
            driver_cmd_timeout: DRIVER_CMD_TIMEOUT,
            stream_lifetime: STREAM_LIFETIME,
            http_linger: HTTP_LINGER,
            bundle_root: None,
        }
    }

    /// Config from the environment: the resolved state dir plus any
    /// `AGENTS_BRIDGE_TEST_{IDLE,FIRST_BYTE,REPLY_TIMEOUT,FLUSH,ROUND_TRIP,
    /// CONFIRM_GUARD,ENTER_DELAY,DRIVER_CMD,STREAM,LINGER}_MS` and
    /// `AGENTS_BRIDGE_TEST_BUNDLE_ROOT` overrides.
    pub fn from_env() -> std::io::Result<Self> {
        let mut c = Config::with_dir(crate::paths::state_dir()?);
        if let Some(d) = env_ms("AGENTS_BRIDGE_ROUND_TRIP_MS").filter(|d| !d.is_zero()) {
            c.round_trip = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_IDLE_MS") {
            c.idle_exit = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_FIRST_BYTE_MS") {
            c.first_byte_timeout = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_REPLY_TIMEOUT_MS") {
            c.reply_timeout = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_FLUSH_MS") {
            c.flush_delay = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS") {
            c.round_trip = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS") {
            c.confirm_guard = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_ENTER_DELAY_MS") {
            c.enter_delay = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_DRIVER_CMD_MS") {
            c.driver_cmd_timeout = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_STREAM_MS") {
            c.stream_lifetime = d;
        }
        if let Some(d) = env_ms("AGENTS_BRIDGE_TEST_LINGER_MS") {
            c.http_linger = d;
        }
        if let Some(p) = std::env::var_os("AGENTS_BRIDGE_TEST_BUNDLE_ROOT") {
            c.bundle_root = Some(PathBuf::from(p));
        }
        Ok(c)
    }
}

/// Settings file in the state dir (SPEC.md 4.7).
pub const SETTINGS_FILE: &str = "config.json";

/// Which side of the agent's pane the prompt editor opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Right,
    Down,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Right => "right",
            Direction::Down => "down",
        }
    }
}

/// Prompt editor pane layout (SPEC.md 4.7): the editor's share (`size`, in
/// (0, 1)) of the agent's pane, split off on `direction`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EditorPane {
    pub direction: Direction,
    pub size: f64,
}

pub const DEFAULT_DIRECTION: Direction = Direction::Right;
pub const DEFAULT_SIZE: f64 = 0.5;

impl Default for EditorPane {
    fn default() -> Self {
        EditorPane {
            direction: DEFAULT_DIRECTION,
            size: DEFAULT_SIZE,
        }
    }
}

/// Result of reading `config.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedEditorPane {
    pub pane: EditorPane,
    /// The file the values came from; `None` when it does not exist (defaults).
    pub source: Option<PathBuf>,
    /// One line per problem, each naming the file. The server logs them.
    pub warnings: Vec<String>,
}

/// Read `<dir>/config.json`. Never fails: a missing file means defaults, and
/// an unreadable file, bad JSON or an invalid field falls back per field with
/// a warning.
pub fn load_editor_pane(dir: &Path) -> LoadedEditorPane {
    let path = dir.join(SETTINGS_FILE);
    let name = path.display().to_string();
    let mut out = LoadedEditorPane {
        pane: EditorPane::default(),
        source: None,
        warnings: Vec::new(),
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return out,
        Err(e) => {
            out.source = Some(path);
            out.warnings.push(format!("{name}: cannot read: {e}"));
            return out;
        }
    };
    out.source = Some(path);
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            out.warnings.push(format!("{name}: not valid JSON: {e}"));
            return out;
        }
    };
    let Some(root) = value.as_object() else {
        out.warnings
            .push(format!("{name}: top level is not an object"));
        return out;
    };
    let Some(section) = root.get("editor_pane") else {
        return out;
    };
    let Some(section) = section.as_object() else {
        out.warnings
            .push(format!("{name}: editor_pane is not an object"));
        return out;
    };
    match section.get("direction") {
        None => {}
        Some(v) => match v.as_str() {
            Some("right") => out.pane.direction = Direction::Right,
            Some("down") => out.pane.direction = Direction::Down,
            _ => out.warnings.push(format!(
                "{name}: editor_pane.direction must be \"right\" or \"down\", got {v}; using {}",
                DEFAULT_DIRECTION.as_str()
            )),
        },
    }
    match section.get("size") {
        None => {}
        Some(v) => match v.as_f64().filter(|n| *n > 0.0 && *n < 1.0) {
            Some(n) => out.pane.size = n,
            None => out.warnings.push(format!(
                "{name}: editor_pane.size must be a number above 0 and below 1, got {v}; using {DEFAULT_SIZE}"
            )),
        },
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(content: Option<&str>) -> LoadedEditorPane {
        let t = tempfile::tempdir().unwrap();
        if let Some(c) = content {
            std::fs::write(t.path().join(SETTINGS_FILE), c).unwrap();
        }
        load_editor_pane(t.path())
    }

    fn pane(d: Direction, size: f64) -> EditorPane {
        EditorPane { direction: d, size }
    }

    #[test]
    fn no_file_is_defaults_without_warning() {
        let l = load(None);
        assert_eq!(l.pane, pane(Direction::Right, 0.5));
        assert!(l.source.is_none() && l.warnings.is_empty());
    }

    #[test]
    fn full_settings() {
        let l = load(Some(r#"{"editor_pane":{"direction":"down","size":0.35}}"#));
        assert_eq!(l.pane, pane(Direction::Down, 0.35));
        assert!(l.source.is_some() && l.warnings.is_empty());
    }

    #[test]
    fn one_field_keeps_the_other_default() {
        let l = load(Some(r#"{"editor_pane":{"size":0.4}}"#));
        assert_eq!(l.pane, pane(Direction::Right, 0.4));
        assert!(l.warnings.is_empty());
        let l = load(Some(r#"{"editor_pane":{"direction":"down"}}"#));
        assert_eq!(l.pane, pane(Direction::Down, 0.5));
    }

    #[test]
    fn empty_object_and_other_keys_are_fine() {
        assert!(load(Some("{}")).warnings.is_empty());
        assert!(load(Some(r#"{"future":1}"#)).warnings.is_empty());
    }

    #[test]
    fn not_json_falls_back_and_names_the_file() {
        let l = load(Some("not json"));
        assert_eq!(l.pane, EditorPane::default());
        assert_eq!(l.warnings.len(), 1);
        assert!(l.warnings[0].contains("config.json"), "{:?}", l.warnings);
    }

    #[test]
    fn wrong_shapes_fall_back() {
        for c in ["[]", r#"{"editor_pane":3}"#] {
            let l = load(Some(c));
            assert_eq!(l.pane, EditorPane::default(), "{c}");
            assert_eq!(l.warnings.len(), 1, "{c}");
        }
    }

    #[test]
    fn bad_direction_falls_back_per_field() {
        let l = load(Some(r#"{"editor_pane":{"direction":"left","size":0.3}}"#));
        assert_eq!(l.pane, pane(Direction::Right, 0.3));
        assert_eq!(l.warnings.len(), 1);
        assert!(l.warnings[0].contains("direction"));
    }

    #[test]
    fn bad_sizes_fall_back_per_field() {
        for size in ["0", "1", "1.5", "-0.2", r#""0.5""#, "null", "true"] {
            let c = format!(r#"{{"editor_pane":{{"direction":"down","size":{size}}}}}"#);
            let l = load(Some(&c));
            assert_eq!(l.pane, pane(Direction::Down, 0.5), "size {size}");
            assert_eq!(l.warnings.len(), 1, "size {size}");
            assert!(l.warnings[0].contains("size"), "size {size}");
        }
    }

    #[test]
    fn round_trip_defaults_to_15_s() {
        assert_eq!(
            Config::with_dir(PathBuf::from("x")).round_trip,
            Duration::from_secs(15)
        );
    }
}
