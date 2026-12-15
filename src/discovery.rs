//! `bridge.json` (SPEC.md 4.3): read, write after bind, pid-guarded removal.

use crate::paths::write_atomic;
use crate::proto::{PROTOCOL_MAJOR, PROTOCOL_MINOR};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u64,
    pub minor: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovery {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub version: String,
    pub protocol: ProtocolVersion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<String>,
}

pub const FILE: &str = "bridge.json";

/// A fresh random token: 32 bytes, base64url without padding (43 chars).
pub fn new_token() -> String {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).expect("system randomness unavailable");
    URL_SAFE_NO_PAD.encode(buf)
}

/// Write `bridge.json` atomically (mode 0600).
pub fn write(dir: &Path, d: &Discovery) -> io::Result<()> {
    let bytes = serde_json::to_vec(d).map_err(io::Error::other)?;
    write_atomic(&dir.join(FILE), &bytes)
}

/// Read and parse `bridge.json`.
pub fn read(dir: &Path) -> io::Result<Discovery> {
    let bytes = std::fs::read(dir.join(FILE))?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Remove `bridge.json` only if it currently names `pid` (so a replacement
/// server's file is never deleted). Missing or unreadable files are ignored.
pub fn remove_if_ours(dir: &Path, pid: u32) {
    if let Ok(d) = read(dir) {
        if d.pid == pid {
            let _ = std::fs::remove_file(dir.join(FILE));
        }
    }
}

/// Absolute path of the `agents-bridge-gedit` helper next to this executable,
/// if it exists.
pub fn editor_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        "agents-bridge-gedit.exe"
    } else {
        "agents-bridge-gedit"
    };
    let p = exe.parent()?.join(name);
    if p.is_file() {
        Some(p.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// The discovery record for this process listening on `port`.
pub fn current(port: u16, token: String) -> Discovery {
    Discovery {
        pid: std::process::id(),
        port,
        token,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol: ProtocolVersion {
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
        },
        editor: editor_path(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 43);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(a, b);
    }

    #[test]
    fn write_read_roundtrip() {
        let t = tempfile::tempdir().unwrap();
        let d = current(1234, new_token());
        write(t.path(), &d).unwrap();
        assert_eq!(read(t.path()).unwrap(), d);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(t.path().join(FILE)).unwrap();
            assert_eq!(m.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn remove_only_if_ours() {
        let t = tempfile::tempdir().unwrap();
        let mut d = current(1, "tok".into());
        d.pid = 4242;
        write(t.path(), &d).unwrap();
        remove_if_ours(t.path(), 1);
        assert!(t.path().join(FILE).exists());
        remove_if_ours(t.path(), 4242);
        assert!(!t.path().join(FILE).exists());
        remove_if_ours(t.path(), 4242); // missing: no panic
    }
}
