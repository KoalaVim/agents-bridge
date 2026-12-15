//! Runtime configuration: the state dir and every timeout (SPEC.md 12).
//!
//! Timeouts have SPEC defaults. Tests can shorten them through environment
//! variables (`AGENTS_BRIDGE_TEST_*`, in milliseconds); these are test knobs,
//! not part of the public surface.

use std::path::PathBuf;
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
    /// Editor round trip timeout, from the press attempt returning (2 s).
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
pub const ROUND_TRIP: Duration = Duration::from_secs(2);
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
