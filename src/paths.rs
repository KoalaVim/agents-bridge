//! State dir resolution and permissions (SPEC.md 4.1).

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Resolve the state dir: `$AGENTS_BRIDGE_DIR` if set and non-empty, else the
/// platform default. Does not create it.
pub fn state_dir() -> io::Result<PathBuf> {
    resolve_state_dir(|k| std::env::var(k).ok(), dirs::home_dir())
}

/// Target OS for state dir resolution; a plain enum so every branch is
/// unit-testable on every host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Os {
    Mac,
    Linux,
    Windows,
}

/// Pure resolution logic behind [`state_dir`], for the current target OS.
pub fn resolve_state_dir(
    env: impl Fn(&str) -> Option<String>,
    home: Option<PathBuf>,
) -> io::Result<PathBuf> {
    let os = if cfg!(windows) {
        Os::Windows
    } else if cfg!(target_os = "macos") {
        Os::Mac
    } else {
        Os::Linux
    };
    resolve_for(os, env, home)
}

fn resolve_for(
    os: Os,
    env: impl Fn(&str) -> Option<String>,
    home: Option<PathBuf>,
) -> io::Result<PathBuf> {
    if let Some(d) = env("AGENTS_BRIDGE_DIR").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    let no_home = || io::Error::new(io::ErrorKind::NotFound, "cannot determine home directory");
    match os {
        Os::Mac => {
            let home = home.ok_or_else(no_home)?;
            Ok(home.join("Library/Application Support/agents-bridge"))
        }
        Os::Windows => {
            // `%LOCALAPPDATA%\agents-bridge`. If it is unset, empty or relative
            // we use `<home>\AppData\Local` (its documented default) rather than
            // `dirs::data_local_dir()`, which would make this function impure.
            // No ACL changes: a dir under the profile inherits user-only access.
            if let Some(x) = env("LOCALAPPDATA").filter(|x| !x.is_empty()) {
                let p = PathBuf::from(x);
                if p.is_absolute() {
                    return Ok(p.join("agents-bridge"));
                }
            }
            let home = home.ok_or_else(no_home)?;
            Ok(home.join("AppData").join("Local").join("agents-bridge"))
        }
        Os::Linux => {
            if let Some(x) = env("XDG_STATE_HOME").filter(|x| !x.is_empty()) {
                let p = PathBuf::from(x);
                if p.is_absolute() {
                    return Ok(p.join("agents-bridge"));
                }
            }
            let home = home.ok_or_else(no_home)?;
            Ok(home.join(".local/state/agents-bridge"))
        }
    }
}

/// Create the state dir (mode 0700 on unix) if missing. Missing parents are
/// created too; the mode applies to the final dir only, and only when we
/// created it.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

/// `rename`, retried briefly on Windows where antivirus/indexers may hold the
/// file open for a moment (PermissionDenied). Plain `rename` elsewhere.
fn rename_retry(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut tries = 0;
        loop {
            match std::fs::rename(from, to) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tries < 10 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                r => return r,
            }
        }
    }
    #[cfg(not(windows))]
    std::fs::rename(from, to)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `contents` to `path` atomically (temp file in the same dir, fsync,
/// rename), mode 0600 on unix.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
        .to_string_lossy();
    let tmp = path.with_file_name(format!(
        ".{}.{}.{}.tmp",
        name,
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let res = (|| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
        drop(f);
        rename_retry(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }
    fn home() -> Option<PathBuf> {
        Some(PathBuf::from("/home/u"))
    }
    /// `s` as an absolute path on the host running the test: `/x` is not
    /// absolute on Windows (no drive), so prefix one there.
    fn abs(s: &str) -> String {
        if cfg!(windows) {
            format!("C:{s}")
        } else {
            s.to_owned()
        }
    }

    #[test]
    fn env_override_wins() {
        for mac in [Os::Mac, Os::Linux, Os::Windows] {
            let p = resolve_for(mac, env(&[("AGENTS_BRIDGE_DIR", "/x/y")]), home()).unwrap();
            assert_eq!(p, PathBuf::from("/x/y"));
        }
    }

    #[test]
    fn empty_or_unset_env_uses_default() {
        let mac = PathBuf::from("/home/u/Library/Application Support/agents-bridge");
        let lin = PathBuf::from("/home/u/.local/state/agents-bridge");
        assert_eq!(
            resolve_for(Os::Mac, env(&[("AGENTS_BRIDGE_DIR", "")]), home()).unwrap(),
            mac
        );
        assert_eq!(resolve_for(Os::Mac, env(&[]), home()).unwrap(), mac);
        assert_eq!(
            resolve_for(Os::Linux, env(&[("AGENTS_BRIDGE_DIR", "")]), home()).unwrap(),
            lin
        );
        assert_eq!(resolve_for(Os::Linux, env(&[]), home()).unwrap(), lin);
    }

    #[test]
    fn linux_xdg_state_home() {
        let xdg = abs("/xdg");
        let p = resolve_for(Os::Linux, env(&[("XDG_STATE_HOME", &xdg)]), home()).unwrap();
        assert_eq!(p, PathBuf::from(&xdg).join("agents-bridge"));
        let lin = PathBuf::from("/home/u/.local/state/agents-bridge");
        assert_eq!(
            resolve_for(Os::Linux, env(&[("XDG_STATE_HOME", "")]), home()).unwrap(),
            lin
        );
        assert_eq!(
            resolve_for(Os::Linux, env(&[("XDG_STATE_HOME", "rel")]), home()).unwrap(),
            lin
        );
    }

    #[test]
    fn windows_localappdata() {
        let w = |pairs: &[(&str, &str)]| resolve_for(Os::Windows, env(pairs), home()).unwrap();
        let la = abs("/la");
        assert_eq!(
            w(&[("LOCALAPPDATA", &la)]),
            PathBuf::from(&la).join("agents-bridge")
        );
        let fallback = PathBuf::from("/home/u")
            .join("AppData")
            .join("Local")
            .join("agents-bridge");
        assert_eq!(w(&[]), fallback);
        assert_eq!(w(&[("LOCALAPPDATA", "")]), fallback);
        assert_eq!(w(&[("LOCALAPPDATA", "rel")]), fallback);
        assert!(resolve_for(Os::Windows, env(&[]), None).is_err());
    }

    #[test]
    fn no_home_is_error() {
        assert!(resolve_for(Os::Mac, env(&[]), None).is_err());
        assert!(resolve_for(Os::Linux, env(&[]), None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn dir_mode_0700() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("a/state");
        ensure_dir(&d).unwrap();
        assert_eq!(
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        ensure_dir(&d).unwrap(); // idempotent
    }

    #[cfg(unix)]
    #[test]
    fn file_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("f.json");
        write_atomic(&f, b"x").unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn atomic_replace_leaves_no_temp() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("f.json");
        write_atomic(&f, b"one").unwrap();
        write_atomic(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 1);
    }

    #[test]
    fn write_error_cleans_up() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("missing/f.json");
        assert!(write_atomic(&f, b"x").is_err());
    }
}
