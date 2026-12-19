//! Built-in herdr-app driver for `app:` keys (SPEC.md 11.1).
//!
//! Step 1 runs `herdr-app do terminal.send_key <json>`; if that fails, step 2
//! runs `hc keys <id> <k>`. Commands get an argument vector (never a shell),
//! null stdio and a per-command timeout, and are killed on timeout.

use super::PressKey;
use crate::agent_ops::{KeyItem, NamedKey};
use crate::config::Config;
use crate::proto::{BridgeError, ErrorCode};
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

/// Production entry point for a sequence: resolve (and cache) both CLIs,
/// then press each item.
pub async fn press_keys(
    config: &Config,
    id: &str,
    scope: Option<&str>,
    items: &[KeyItem],
    gap: Duration,
) -> Result<&'static str, BridgeError> {
    let herdr_app = resolve(Cli::HerdrApp, config);
    let hc = resolve(Cli::Hc, config);
    press_items(
        herdr_app.as_deref(),
        hc.as_deref(),
        id,
        scope,
        items,
        gap,
        config.driver_cmd_timeout,
    )
    .await
}

/// The name `terminal.send_key` knows for `key` (keys.json syntax).
fn send_key_name(key: NamedKey) -> &'static str {
    match key {
        NamedKey::Backtab => "shift-tab",
        k => k.as_str(),
    }
}

/// The name `hc keys` knows for `key`.
fn hc_name(key: NamedKey) -> &'static str {
    match key {
        NamedKey::Escape => "esc",
        NamedKey::Backtab => "shift+tab",
        k => k.as_str(),
    }
}

/// Press a sequence with explicit CLI paths (`None` = not found), one item
/// at a time with `gap` between items, stopping at the first item that
/// cannot be pressed: the error carries `data: {pressed}`. Each item tries
/// herdr-app first and falls back to `hc` on its own (SPEC.md 11.1).
/// Returns the path used: `herdr-app`, `hc` or `mixed`.
pub async fn press_items(
    herdr_app: Option<&Path>,
    hc: Option<&Path>,
    id: &str,
    scope: Option<&str>,
    items: &[KeyItem],
    gap: Duration,
    timeout: Duration,
) -> Result<&'static str, BridgeError> {
    let mut via: Option<&'static str> = None;
    for (i, item) in items.iter().enumerate() {
        if i > 0 && !gap.is_zero() {
            tokio::time::sleep(gap).await;
        }
        match press_item(herdr_app, hc, id, scope, item, timeout).await {
            Ok(path) => {
                via = Some(match via {
                    Some(p) if p != path => "mixed",
                    _ => path,
                })
            }
            Err(e) => return Err(e.with_data(serde_json::json!({"pressed": i}))),
        }
    }
    Ok(via.unwrap_or("herdr-app"))
}

async fn press_item(
    herdr_app: Option<&Path>,
    hc: Option<&Path>,
    id: &str,
    scope: Option<&str>,
    item: &KeyItem,
    timeout: Duration,
) -> Result<&'static str, BridgeError> {
    if let Some(p) = herdr_app {
        let (op, json) = match item {
            KeyItem::Key(k) => (
                "terminal.send_key",
                serde_json::json!({"terminal": id, "keys": send_key_name(*k)}),
            ),
            KeyItem::Text(t) => (
                "terminal.send_text",
                serde_json::json!({"terminal": id, "text": t}),
            ),
        };
        let args = ["do".to_owned(), op.to_owned(), json.to_string()];
        if run(p, &args, scope, timeout).await {
            return Ok("herdr-app");
        }
    }
    if let Some(p) = hc {
        let mut args = vec!["keys".to_owned(), id.to_owned()];
        match item {
            KeyItem::Key(k) => args.push(hc_name(*k).to_owned()),
            // One single-character key per character: `hc keys` can't paste.
            KeyItem::Text(t) if t.is_ascii() => args.extend(t.chars().map(|c| match c {
                ' ' => "space".to_owned(),
                c => c.to_string(),
            })),
            KeyItem::Text(_) => {
                return Err(BridgeError::new(
                    ErrorCode::Unsupported,
                    "hc keys cannot type non-ASCII text",
                ))
            }
        }
        if run(p, &args, scope, timeout).await {
            return Ok("hc");
        }
    }
    Err(BridgeError::unavailable(
        "could not press the key with herdr-app or hc",
    ))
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
    mod items {
        use super::*;
        use crate::agent_ops::{KeyItem, NamedKey};
        use crate::proto::ErrorCode;
        use serde_json::json;
        use std::time::Instant;

        fn key(k: NamedKey) -> KeyItem {
            KeyItem::Key(k)
        }

        fn text(t: &str) -> KeyItem {
            KeyItem::Text(t.to_owned())
        }

        /// Fails (exit 1) on its `n`-th call, counting its own log's lines.
        fn failing_on(n: u32, log: &Path) -> String {
            format!(
                "[ \"$(/usr/bin/wc -l < {})\" -eq {n} ] && exit 1\nexit 0",
                log.display()
            )
        }

        #[tokio::test]
        async fn keys_and_text_use_send_key_and_send_text() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let h = stub(d.path(), "herdr-app", &log, "exit 0");
            let c = stub(d.path(), "hc", &log, "exit 0");
            let items = [
                key(NamedKey::Digit(3)),
                text("split \"step\" 3"),
                key(NamedKey::Escape),
                key(NamedKey::Enter),
            ];
            let via = press_items(
                Some(&h),
                Some(&c),
                "t1",
                Some("/s"),
                &items,
                Duration::ZERO,
                T,
            )
            .await
            .unwrap();
            assert_eq!(via, "herdr-app");
            let h = h.display();
            let end = "HC_TERMINAL_SOCKET=/s";
            assert_eq!(
                lines(&log),
                vec![
                    format!("{h} do terminal.send_key {{\"keys\":\"3\",\"terminal\":\"t1\"}} {end}"),
                    format!(
                        "{h} do terminal.send_text {{\"terminal\":\"t1\",\"text\":\"split \\\"step\\\" 3\"}} {end}"
                    ),
                    format!("{h} do terminal.send_key {{\"keys\":\"escape\",\"terminal\":\"t1\"}} {end}"),
                    format!("{h} do terminal.send_key {{\"keys\":\"enter\",\"terminal\":\"t1\"}} {end}"),
                ]
            );
        }

        #[tokio::test]
        async fn every_named_key_has_its_herdr_app_name() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let h = stub(d.path(), "herdr-app", &log, "exit 0");
            let names = [
                "up",
                "down",
                "left",
                "right",
                "enter",
                "tab",
                "escape",
                "space",
                "backspace",
                "0",
                "1",
                "9",
            ];
            let items: Vec<KeyItem> = names
                .iter()
                .map(|n| key(NamedKey::parse(n).unwrap()))
                .collect();
            press_items(Some(&h), None, "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap();
            let got = lines(&log);
            assert_eq!(got.len(), names.len());
            for (line, name) in got.iter().zip(names) {
                assert!(
                    line.contains(&format!("\"keys\":\"{name}\"")),
                    "{name}: {line}"
                );
            }
        }

        #[tokio::test]
        async fn backtab_is_shift_tab_for_herdr_app_and_for_hc() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let h = stub(d.path(), "herdr-app", &log, "exit 0");
            let c = stub(d.path(), "hc", &log, "exit 0");
            let items = [key(NamedKey::Backtab)];
            press_items(Some(&h), None, "t1", Some("/s"), &items, Duration::ZERO, T)
                .await
                .unwrap();
            assert_eq!(
                lines(&log),
                vec![format!(
                    "{} do terminal.send_key {{\"keys\":\"shift-tab\",\"terminal\":\"t1\"}} HC_TERMINAL_SOCKET=/s",
                    h.display()
                )]
            );
            let log2 = d.path().join("log2");
            let c2 = stub(d.path(), "hc2", &log2, "exit 0");
            press_items(None, Some(&c2), "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap();
            assert_eq!(
                lines(&log2),
                vec![format!(
                    "{} keys t1 shift+tab HC_TERMINAL_SOCKET=",
                    c2.display()
                )]
            );
            let _ = c;
        }

        #[tokio::test]
        async fn falls_back_to_hc_for_the_failing_item_only() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let (hlog, clog) = (d.path().join("hlog"), d.path().join("clog"));
            // herdr-app fails on its 2nd call: the text item.
            let h = stub(d.path(), "herdr-app", &hlog, &failing_on(2, &hlog));
            let c = stub(d.path(), "hc", &clog, "exit 0");
            let items = [
                key(NamedKey::Down),
                text("a b"),
                key(NamedKey::Escape),
                key(NamedKey::Enter),
            ];
            let via = press_items(
                Some(&h),
                Some(&c),
                "t1",
                Some("/s"),
                &items,
                Duration::ZERO,
                T,
            )
            .await
            .unwrap();
            assert_eq!(via, "mixed");
            let hl = lines(&hlog);
            assert_eq!(hl.len(), 4, "{hl:?}");
            assert!(hl[0].contains("\"keys\":\"down\""), "{hl:?}");
            assert!(hl[1].contains("terminal.send_text"), "{hl:?}");
            assert!(hl[2].contains("\"keys\":\"escape\""), "{hl:?}");
            assert!(hl[3].contains("\"keys\":\"enter\""), "{hl:?}");
            // Only the text went to hc, one character per argument.
            assert_eq!(
                lines(&clog),
                vec![format!(
                    "{} keys t1 a space b HC_TERMINAL_SOCKET=/s",
                    c.display()
                )]
            );
        }

        #[tokio::test]
        async fn without_herdr_app_hc_gets_every_item() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let c = stub(d.path(), "hc", &log, "exit 0");
            let items = [
                key(NamedKey::Escape),
                key(NamedKey::Digit(2)),
                key(NamedKey::Space),
                text("Hi, you 9"),
                key(NamedKey::Enter),
            ];
            let via = press_items(None, Some(&c), "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap();
            assert_eq!(via, "hc");
            let c = c.display();
            let end = "HC_TERMINAL_SOCKET=";
            assert_eq!(
                lines(&log),
                vec![
                    format!("{c} keys t1 esc {end}"),
                    format!("{c} keys t1 2 {end}"),
                    format!("{c} keys t1 space {end}"),
                    format!("{c} keys t1 H i , space y o u space 9 {end}"),
                    format!("{c} keys t1 enter {end}"),
                ]
            );
        }

        #[tokio::test]
        async fn non_ascii_text_is_unsupported_in_the_fallback_only() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let h = stub(d.path(), "herdr-app", &log, "exit 0");
            let c = stub(d.path(), "hc", &log, "exit 0");
            let items = [key(NamedKey::Digit(1)), text("héllo")];
            // herdr-app pastes it whole.
            press_items(Some(&h), Some(&c), "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap();
            assert_eq!(lines(&log).len(), 2);
            // hc cannot.
            let log2 = d.path().join("log2");
            let c2 = stub(d.path(), "hc2", &log2, "exit 0");
            let e = press_items(None, Some(&c2), "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::Unsupported);
            assert_eq!(e.data, Some(json!({"pressed": 1})));
            assert_eq!(lines(&log2).len(), 1, "only the digit was pressed");
        }

        #[tokio::test]
        async fn the_first_failed_item_stops_the_sequence() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let h = stub(d.path(), "herdr-app", &log, &failing_on(3, &log));
            let items: Vec<KeyItem> = (1..=4).map(|n| key(NamedKey::Digit(n))).collect();
            let e = press_items(Some(&h), None, "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::Unavailable);
            assert_eq!(e.data, Some(json!({"pressed": 2})));
            assert_eq!(lines(&log).len(), 3, "item 4 was never tried");
            // Nothing found at all: nothing pressed.
            let e = press_items(None, None, "t1", None, &items, Duration::ZERO, T)
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::Unavailable);
            assert_eq!(e.data, Some(json!({"pressed": 0})));
        }

        #[tokio::test]
        async fn items_are_gap_apart() {
            let _g = STUBS.lock().await;
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("log");
            let h = stub(d.path(), "herdr-app", &log, "exit 0");
            let items: Vec<KeyItem> = (1..=3).map(|n| key(NamedKey::Digit(n))).collect();
            let start = Instant::now();
            press_items(
                Some(&h),
                None,
                "t1",
                None,
                &items,
                Duration::from_millis(200),
                T,
            )
            .await
            .unwrap();
            // Two gaps: none before the first item or after the last.
            let took = start.elapsed();
            assert!(took >= Duration::from_millis(400), "{took:?}");
            assert_eq!(lines(&log).len(), 3);
        }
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
