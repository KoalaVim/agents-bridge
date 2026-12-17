//! Built-in herdr-app driver for `app:` keys (SPEC.md 11.1).
//!
//! Step 1 runs `herdr-app do terminal.send_key <json>`; if that fails, step 2
//! runs `hc keys <id> <k>`. Commands get an argument vector (never a shell),
//! null stdio and a per-command timeout, and are killed on timeout.

use super::PressKey;
use crate::config::Config;
use crate::proto::BridgeError;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::process::Command;

fn is_executable(p: &Path) -> bool {
    let Ok(md) = std::fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        // Windows: any regular file (the extension was already matched).
        true
    }
}

/// Executable extensions to try for each PATH dir: `PATHEXT` on Windows
/// (default `.COM;.EXE;.BAT;.CMD`), a single empty extension elsewhere.
pub fn path_exts(pathext: Option<&OsStr>) -> Vec<String> {
    if !cfg!(windows) {
        return vec![String::new()];
    }
    let raw = pathext
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_owned());
    raw.split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect()
}

/// First executable regular file `name`+ext (each of `exts`, in order, per
/// PATH dir) in the `path_var` dirs, then the first existing candidate.
pub fn lookup_in(
    name: &str,
    path_var: Option<&OsStr>,
    exts: &[String],
    candidates: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            for ext in exts {
                let p = dir.join(format!("{name}{ext}"));
                if is_executable(&p) {
                    return Some(p);
                }
            }
        }
    }
    candidates.iter().find(|c| c.exists()).cloned()
}

/// [`lookup_in`] with the platform's executable extensions from `PATHEXT`.
pub fn lookup(name: &str, path_var: Option<&OsStr>, candidates: &[PathBuf]) -> Option<PathBuf> {
    let exts = path_exts(std::env::var_os("PATHEXT").as_deref());
    lookup_in(name, path_var, &exts, candidates)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cli {
    HerdrApp,
    Hc,
}

/// Bundle locations for `cli` (SPEC.md 11.1), macOS only in production. With
/// `bundle_root`, `$HOME/...` becomes `root/home/...` and `/Applications/...`
/// becomes `root/Applications/...`.
pub fn bundle_candidates(
    cli: Cli,
    home: Option<&Path>,
    bundle_root: Option<&Path>,
) -> Vec<PathBuf> {
    let (home_dir, apps_dir) = match bundle_root {
        Some(r) => (Some(r.join("home")), r.join("Applications")),
        None => (home.map(Path::to_path_buf), PathBuf::from("/Applications")),
    };
    let mut v = Vec::new();
    match cli {
        Cli::HerdrApp => {
            if let Some(h) = &home_dir {
                v.push(h.join("Applications/Herdr.app/Contents/MacOS/Herdr"));
            }
            v.push(apps_dir.join("Herdr.app/Contents/MacOS/Herdr"));
        }
        Cli::Hc => {
            if let Some(h) = &home_dir {
                v.push(h.join(".local/share/herdr-core/current/Contents/MacOS/herdr-core"));
            }
        }
    }
    v
}

fn resolve(cli: Cli, config: &Config) -> Option<PathBuf> {
    let (name, cell) = match cli {
        Cli::HerdrApp => ("herdr-app", &HERDR_APP),
        Cli::Hc => ("hc", &HC),
    };
    cell.get_or_init(|| {
        let cands = if cfg!(target_os = "macos") {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            bundle_candidates(cli, home.as_deref(), config.bundle_root.as_deref())
        } else {
            Vec::new()
        };
        lookup(name, std::env::var_os("PATH").as_deref(), &cands)
    })
    .clone()
}

static HERDR_APP: OnceLock<Option<PathBuf>> = OnceLock::new();
static HC: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Production entry point: resolve (and cache) both CLIs, then press.
pub async fn press(
    config: &Config,
    id: &str,
    scope: Option<&str>,
    key: PressKey,
) -> Result<&'static str, BridgeError> {
    let herdr_app = resolve(Cli::HerdrApp, config);
    let hc = resolve(Cli::Hc, config);
    press_with(
        herdr_app.as_deref(),
        hc.as_deref(),
        id,
        scope,
        key,
        config.driver_cmd_timeout,
    )
    .await
}

/// Run one command; true on exit status 0. A timeout kills the child.
async fn run(prog: &Path, args: &[String], scope: Option<&str>, timeout: Duration) -> bool {
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Always set or clear it, so an inherited value never leaks to the wrong
    // terminal host.
    match scope {
        Some(s) => cmd.env("HC_TERMINAL_SOCKET", s),
        None => cmd.env_remove("HC_TERMINAL_SOCKET"),
    };
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => status.success(),
        Ok(Err(_)) => false,
        Err(_) => {
            let _ = child.kill().await;
            false
        }
    }
}

/// The two-step press with explicit CLI paths (`None` = not found).
pub async fn press_with(
    herdr_app: Option<&Path>,
    hc: Option<&Path>,
    id: &str,
    scope: Option<&str>,
    key: PressKey,
    timeout: Duration,
) -> Result<&'static str, BridgeError> {
    let (dash, plus) = match key {
        PressKey::Editor => ("ctrl-g", "ctrl+g"),
        PressKey::Enter => ("enter", "enter"),
    };
    if let Some(p) = herdr_app {
        let json = serde_json::json!({"terminal": id, "keys": dash}).to_string();
        let args = ["do".to_owned(), "terminal.send_key".to_owned(), json];
        if run(p, &args, scope, timeout).await {
            return Ok("herdr-app");
        }
    }
    if let Some(p) = hc {
        let args = ["keys".to_owned(), id.to_owned(), plus.to_owned()];
        if run(p, &args, scope, timeout).await {
            return Ok("hc");
        }
    }
    Err(BridgeError::unavailable(
        "could not press the key with herdr-app or hc",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes the tests that write a stub and then run it. On Linux, a
    /// process another test thread forks while a stub is still open for
    /// writing inherits that fd until its exec, so exec'ing the stub can fail
    /// with ETXTBSY. Then the driver falls back to `hc` and the test sees one
    /// call where it expected two.
    static STUBS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Stub CLI that logs `$0 $@ HC_TERMINAL_SOCKET=...` then runs `tail`
    /// (`exit N`). On Windows it is `<name>.cmd`; the returned path is the file.
    #[cfg(unix)]
    fn stub(dir: &Path, name: &str, log: &Path, tail: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        let body = format!(
            "#!/bin/sh\necho \"$0 $@ HC_TERMINAL_SOCKET=$HC_TERMINAL_SOCKET\" >> {}\n{tail}\n",
            log.display()
        );
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(windows)]
    fn stub(dir: &Path, name: &str, log: &Path, tail: &str) -> PathBuf {
        let p = dir.join(format!("{name}.cmd"));
        let tail = tail.replace("exit ", "exit /b ");
        let body = format!(
            "@echo off\r\n>> \"{}\" echo %0 %* HC_TERMINAL_SOCKET=%HC_TERMINAL_SOCKET%\r\n{tail}\r\n",
            log.display()
        );
        std::fs::write(&p, body).unwrap();
        p
    }

    fn lines(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    const T: Duration = Duration::from_secs(5);

    #[cfg(unix)]
    #[tokio::test]
    async fn herdr_app_ok_has_exact_argv() {
        let _g = STUBS.lock().await;
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let h = stub(d.path(), "herdr-app", &log, "exit 0");
        let c = stub(d.path(), "hc", &log, "exit 0");
        press_with(Some(&h), Some(&c), "t1", None, PressKey::Editor, T)
            .await
            .unwrap();
        assert_eq!(
            lines(&log),
            vec![format!(
                "{} do terminal.send_key {{\"keys\":\"ctrl-g\",\"terminal\":\"t1\"}} HC_TERMINAL_SOCKET=",
                h.display()
            )]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn falls_back_to_hc_when_missing_or_failing() {
        let _g = STUBS.lock().await;
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let c = stub(d.path(), "hc", &log, "exit 0");
        press_with(
            None,
            Some(&c),
            "t1",
            Some("/tmp/hc.sock"),
            PressKey::Editor,
            T,
        )
        .await
        .unwrap();
        assert_eq!(
            lines(&log),
            vec![format!(
                "{} keys t1 ctrl+g HC_TERMINAL_SOCKET=/tmp/hc.sock",
                c.display()
            )]
        );
        let log2 = d.path().join("log2");
        let h = stub(d.path(), "herdr-app", &log2, "exit 1");
        let c2 = stub(d.path(), "hc2", &log2, "exit 0");
        press_with(Some(&h), Some(&c2), "t1", Some("/s"), PressKey::Enter, T)
            .await
            .unwrap();
        let l = lines(&log2);
        assert_eq!(l.len(), 2);
        assert!(l[0].ends_with("HC_TERMINAL_SOCKET=/s") && l[0].contains("do terminal.send_key"));
        assert!(l[1].contains("keys t1 enter") && l[1].ends_with("HC_TERMINAL_SOCKET=/s"));
    }

    // batch files go through cmd.exe with its own escaping, so the JSON
    // argument's quotes are not asserted exactly.
    #[cfg(windows)]
    #[tokio::test]
    async fn herdr_app_ok_has_expected_argv() {
        let _g = STUBS.lock().await;
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let h = stub(d.path(), "herdr-app", &log, "exit 0");
        let c = stub(d.path(), "hc", &log, "exit 0");
        press_with(Some(&h), Some(&c), "t1", None, PressKey::Editor, T)
            .await
            .unwrap();
        let l = lines(&log);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].contains("do terminal.send_key"), "{l:?}");
        assert!(l[0].contains("ctrl-g") && l[0].contains("t1"), "{l:?}");
        assert!(l[0].ends_with("HC_TERMINAL_SOCKET="), "{l:?}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn falls_back_to_hc_when_missing_or_failing() {
        let _g = STUBS.lock().await;
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let c = stub(d.path(), "hc", &log, "exit 0");
        press_with(None, Some(&c), "t1", Some("hc-sock"), PressKey::Editor, T)
            .await
            .unwrap();
        let l = lines(&log);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].contains("keys t1 ctrl+g"), "{l:?}");
        assert!(l[0].ends_with("HC_TERMINAL_SOCKET=hc-sock"), "{l:?}");
        let log2 = d.path().join("log2");
        let h = stub(d.path(), "herdr-app", &log2, "exit 1");
        let c2 = stub(d.path(), "hc2", &log2, "exit 0");
        press_with(Some(&h), Some(&c2), "t1", Some("s"), PressKey::Enter, T)
            .await
            .unwrap();
        let l = lines(&log2);
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l[0].contains("do terminal.send_key"), "{l:?}");
        assert!(l[1].contains("keys t1 enter"), "{l:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hanging_herdr_app_is_killed_and_hc_tried() {
        let _g = STUBS.lock().await;
        use std::time::Instant;
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let pid = d.path().join("pid");
        let h = stub(
            d.path(),
            "herdr-app",
            &log,
            &format!(
                "[ -n \"$WARM\" ] && exit 0\necho $$ > {}\nexec /bin/sleep 30",
                pid.display()
            ),
        );
        let c = stub(d.path(), "hc", &log, "exit 0");
        // The first run of a fresh script can take 300 ms or more (OS
        // scanning): run both once up front so the short timeout only bites
        // the hanging stub.
        for p in [&h, &c] {
            let warm = std::process::Command::new(p).env("WARM", "1").status();
            assert!(warm.unwrap().success());
        }
        std::fs::remove_file(&log).unwrap();
        let start = Instant::now();
        press_with(
            Some(&h),
            Some(&c),
            "t1",
            None,
            PressKey::Enter,
            Duration::from_millis(300),
        )
        .await
        .unwrap();
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(lines(&log).len(), 2, "{:?}", lines(&log));
        let pid: i32 = std::fs::read_to_string(&pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 only probes for existence.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "sleeper should have been killed");
    }

    #[tokio::test]
    async fn both_failing_is_unavailable() {
        let _g = STUBS.lock().await;
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let h = stub(d.path(), "herdr-app", &log, "exit 1");
        let c = stub(d.path(), "hc", &log, "exit 2");
        let e = press_with(Some(&h), Some(&c), "t1", None, PressKey::Enter, T)
            .await
            .unwrap_err();
        assert_eq!(e.code, crate::proto::ErrorCode::Unavailable);
        let e = press_with(None, None, "t1", None, PressKey::Enter, T)
            .await
            .unwrap_err();
        assert_eq!(e.code, crate::proto::ErrorCode::Unavailable);
    }

    #[cfg(unix)]
    #[test]
    fn lookup_prefers_path_then_candidates() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let cand = d.path().join("cand");
        std::fs::write(&cand, "").unwrap();
        let pv = std::env::join_paths([d.path().join("nope"), bin.clone()]).unwrap();
        // Non-executable file on PATH is skipped.
        let on_path = bin.join("hc");
        std::fs::write(&on_path, "").unwrap();
        std::fs::set_permissions(&on_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            lookup("hc", Some(pv.as_os_str()), std::slice::from_ref(&cand)),
            Some(cand.clone())
        );
        std::fs::set_permissions(&on_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            lookup("hc", Some(pv.as_os_str()), std::slice::from_ref(&cand)),
            Some(on_path)
        );
        assert_eq!(lookup("hc", None, &[d.path().join("missing")]), None);
    }

    fn touch_exe(p: &Path) {
        std::fs::write(p, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn lookup_in_tries_each_dir_and_extension_in_order() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let exts: Vec<String> = [".EXE", ".CMD"].map(String::from).to_vec();
        let pv = std::env::join_paths([&a, &b]).unwrap();
        // A later extension in an earlier dir beats an earlier one in a later dir.
        touch_exe(&a.join("herdr-app.CMD"));
        touch_exe(&b.join("herdr-app.EXE"));
        assert_eq!(
            lookup_in("herdr-app", Some(pv.as_os_str()), &exts, &[]),
            Some(a.join("herdr-app.CMD"))
        );
        // Within one dir the extension order decides.
        touch_exe(&a.join("herdr-app.EXE"));
        assert_eq!(
            lookup_in("herdr-app", Some(pv.as_os_str()), &exts, &[]),
            Some(a.join("herdr-app.EXE"))
        );
        // The bare name is not tried when `exts` has no empty entry.
        touch_exe(&b.join("hc"));
        assert_eq!(lookup_in("hc", Some(pv.as_os_str()), &exts, &[]), None);
        let none = [String::new()];
        assert_eq!(
            lookup_in("hc", Some(pv.as_os_str()), &none, &[]),
            Some(b.join("hc"))
        );
        // Candidates are the last resort.
        let cand = d.path().join("cand");
        std::fs::write(&cand, "").unwrap();
        assert_eq!(
            lookup_in(
                "zz",
                Some(pv.as_os_str()),
                &exts,
                std::slice::from_ref(&cand)
            ),
            Some(cand)
        );
    }

    #[test]
    fn path_exts_defaults_and_parsing() {
        if cfg!(windows) {
            let want: Vec<String> = [".COM", ".EXE", ".BAT", ".CMD"].map(String::from).to_vec();
            assert_eq!(path_exts(None), want);
            assert_eq!(path_exts(Some(OsStr::new(""))), want);
            assert_eq!(
                path_exts(Some(OsStr::new(".EXE; .PS1;;"))),
                vec![".EXE".to_owned(), ".PS1".to_owned()]
            );
        } else {
            assert_eq!(path_exts(None), vec![String::new()]);
        }
    }

    #[test]
    fn bundle_candidates_mapping() {
        let home = Path::new("/home/u");
        assert_eq!(
            bundle_candidates(Cli::HerdrApp, Some(home), None),
            vec![
                PathBuf::from("/home/u/Applications/Herdr.app/Contents/MacOS/Herdr"),
                PathBuf::from("/Applications/Herdr.app/Contents/MacOS/Herdr"),
            ]
        );
        assert_eq!(
            bundle_candidates(Cli::Hc, Some(home), None),
            vec![PathBuf::from(
                "/home/u/.local/share/herdr-core/current/Contents/MacOS/herdr-core"
            )]
        );
        let root = Path::new("/r");
        assert_eq!(
            bundle_candidates(Cli::HerdrApp, Some(home), Some(root)),
            vec![
                PathBuf::from("/r/home/Applications/Herdr.app/Contents/MacOS/Herdr"),
                PathBuf::from("/r/Applications/Herdr.app/Contents/MacOS/Herdr"),
            ]
        );
        assert_eq!(
            bundle_candidates(Cli::Hc, Some(home), Some(root)),
            vec![PathBuf::from(
                "/r/home/.local/share/herdr-core/current/Contents/MacOS/herdr-core"
            )]
        );
    }
}
