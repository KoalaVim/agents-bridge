//! agents-bridge: holds one draft prompt per coding agent and shares it among
//! clients. See `SPEC.md` for the protocol.

pub mod agent_ops;
pub mod client;
pub mod config;
pub mod discovery;
pub mod drafts;
pub mod drivers;
pub mod editor_cmd;
pub mod exchange;
pub mod fallback;
pub mod http;
pub mod http_session;
pub mod jsonl;
pub mod keys;
pub mod lock;
pub mod log;
pub mod ops;
pub mod paths;
pub mod persist;
pub mod proto;
pub mod server;
pub mod session;
pub mod state;

/// Current wall-clock time in Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
