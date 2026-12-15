//! Windows editor path: the `agents-bridge-gedit.exe` name switch, the
//! `cmd /d /s /c` fallback chain (notepad default, 9009 = not found), the
//! built-in `herdr-app.cmd` lookup through PATHEXT, and a real round trip.
//!
//! Hermetic: the editor binary runs under `env_clear()` with only the few
//! variables Windows needs back, and a PATH holding only `.cmd` stubs, so no
//! real editor (notepad) is ever opened.
#![cfg(windows)]

mod common;

use common::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const NO_EDITOR_MSG: &str =
    "agents-bridge: no editor to fall back to; set AGENTS_BRIDGE_FALLBACK_EDITOR";

struct World {
    tmp: tempfile::TempDir,
    state: PathBuf,
    stubs: PathBuf,
    work: PathBuf,
}

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let w = World {
            state: p.join("state"),
            stubs: p.join("stubs"),
            work: p.join("work"),
            tmp,
        };
        for d in [&w.state, &w.stubs, &w.work] {
            std::fs::create_dir_all(d).unwrap();
        }
        w
    }

    /// `<name>.cmd` that records its first two args (one per line) and exits `code`.
    fn stub(&self, name: &str, code: i32) {
        let body = format!(
            "@echo off\r\n> \"{rec}\" echo({a}\r\n>> \"{rec}\" echo({b}\r\nexit /b {code}\r\n",
            rec = self.rec_path(name).display(),
            a = "%~1",
            b = "%~2",
        );
        std::fs::write(self.stubs.join(format!("{name}.cmd")), body).unwrap();
    }

    fn rec_path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(format!("rec_{name}"))
    }

    /// Args the stub got (up to two), or None if it never ran.
    fn rec(&self, name: &str) -> Option<Vec<String>> {
        let s = std::fs::read_to_string(self.rec_path(name)).ok()?;
        let mut v: Vec<String> = s.lines().map(|l| l.trim_end().to_owned()).collect();
        while v.last().is_some_and(String::is_empty) {
            v.pop();
        }
        Some(v)
    }

    fn file(&self, rel: &str) -> PathBuf {
        let f = self.work.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "content").unwrap();
        f
    }

    /// Scrubbed command: only what Windows needs back, PATH = the stub dir.
    fn cmd(
        &self,
        exe: impl AsRef<std::ffi::OsStr>,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Command {
        let mut c = Command::new(exe);
        c.args(args).env_clear();
        for k in ["SystemRoot", "ComSpec", "PATHEXT", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        c.env("AGENTS_BRIDGE_DIR", &self.state)
            .env("PATH", &self.stubs)
            .current_dir(&self.work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            c.env(k, v);
        }
        c
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        bounded_output(self.cmd(bin(), args, env))
    }

    /// Copy of the binary as `<dir>\agents-bridge-gedit.exe`.
    fn gedit_exe(&self, dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let exe = dir.join("agents-bridge-gedit.exe");
        std::fs::copy(bin(), &exe).unwrap();
        exe
    }
}

/// Run to completion, but never hang the suite: if a real editor (notepad)
/// were ever reached it would wait forever, so kill it after 60 s and fail.
fn bounded_output(mut c: Command) -> Output {
    let child = c.spawn().expect("spawn");
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(out) => out.expect("wait"),
        Err(_) => {
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .status();
            panic!("process {pid} did not exit within 60 s (a real editor opened?)");
        }
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("exit code")
}

#[test]
fn gedit_exe_name() {
    let w = World::new();
    w.stub("rec", 4);
    let f = w.file("p.md");
    let fs = f.to_str().unwrap();
    let gedit = w.gedit_exe(&w.tmp.path().join("bin"));
    let env = [("AGENTS_BRIDGE_FALLBACK_EDITOR", "rec")];
    let out = bounded_output(w.cmd(&gedit, &[fs], &env));
    assert_eq!(code(&out), 4, "{out:?}");
    assert_eq!(w.rec("rec"), Some(vec![fs.to_owned()]));
    // Same behaviour as `agents-bridge editor <file>`.
    std::fs::remove_file(w.rec_path("rec")).unwrap();
    let out2 = w.run(&["editor", fs], &env);
    assert_eq!(code(&out2), 4, "{out2:?}");
    assert_eq!(w.rec("rec"), Some(vec![fs.to_owned()]));
}

#[test]
fn stub_cmd_editor_receives_file() {
    let w = World::new();
    w.stub("rec", 0);
    let f = w.file(r"A B\p.md");
    let fs = f.to_str().unwrap();
    let out = w.run(
        &["editor", fs],
        &[("AGENTS_BRIDGE_FALLBACK_EDITOR", "rec -w")],
    );
    assert_eq!(code(&out), 0, "{out:?}");
    assert_eq!(w.rec("rec"), Some(vec!["-w".to_owned(), fs.to_owned()]));
}

#[test]
fn missing_editor_9009_tries_next() {
    let w = World::new();
    w.stub("rec", 0);
    let f = w.file("p.md");
    let fs = f.to_str().unwrap();
    let env = [
        ("AGENTS_BRIDGE_FALLBACK_EDITOR", "nosuch"),
        ("EDITOR", "rec"),
    ];
    let out = w.run(&["editor", fs], &env);
    assert_eq!(code(&out), 0, "{out:?}");
    assert_eq!(w.rec("rec"), Some(vec![fs.to_owned()]));
}

#[test]
fn default_notepad() {
    let w = World::new();
    w.stub("notepad", 3);
    let f = w.file("p.md");
    let fs = f.to_str().unwrap();
    let out = w.run(&["editor", fs], &[]);
    assert_eq!(code(&out), 3, "{out:?}");
    assert_eq!(w.rec("notepad"), Some(vec![fs.to_owned()]));
}

#[test]
fn editor_exit_code_propagates() {
    let w = World::new();
    w.stub("rec", 7);
    let f = w.file("p.md");
    let out = w.run(&["editor", f.to_str().unwrap()], &[("VISUAL", "rec")]);
    assert_eq!(code(&out), 7, "{out:?}");
}

#[test]
fn no_editor_at_all() {
    let w = World::new();
    let f = w.file("p.md");
    // Empty PATH dir and an empty cwd: cmd finds nothing, not even notepad.
    let empty = w.tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let mut c = w.cmd(bin(), &["editor", f.to_str().unwrap()], &[]);
    c.current_dir(&empty);
    let out = bounded_output(c);
    assert_eq!(code(&out), 1, "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), NO_EDITOR_MSG);
}

#[test]
fn self_reference_skipped() {
    let w = World::new();
    w.stub("notepad", 0);
    let f = w.file("p.md");
    let fs = f.to_str().unwrap();
    let out = w.run(
        &["editor", fs],
        &[("EDITOR", r"C:\x\agents-bridge-gedit.exe")],
    );
    assert_eq!(code(&out), 0, "{out:?}");
    assert_eq!(w.rec("notepad"), Some(vec![fs.to_owned()]));
}

// ---- built-in herdr-app driver through PATHEXT ----------------------------

fn prompt_file(s: &Server, name: &str, text: &str) -> String {
    let p = s.tmp.path().join(name);
    std::fs::write(&p, text).unwrap();
    p.to_str().unwrap().to_owned()
}

/// An `editor-call` client that has sent `editor.call`; drop it to "exit".
async fn editor_call(s: &Server, agent: &str, file: &str) -> (Client, serde_json::Value) {
    let mut c = s.client("editor-call", "ec").await;
    let r = c
        .req("editor.call", json!({"agent": agent, "file": file}))
        .await;
    (c, r)
}

/// Make `agent` "editor seen" (nothing pending, nobody listening -> fallback).
async fn see(s: &Server, agent: &str) {
    let f = prompt_file(s, "seen", "");
    let (_c, r) = editor_call(s, agent, &f).await;
    assert_eq!(result(&r), &json!({"fallback": true}));
}

#[tokio::test]
async fn herdr_app_cmd_on_path() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let log = tmp.path().join("calls.log");
    std::fs::write(
        bin_dir.join("herdr-app.cmd"),
        format!("@echo off\r\n>> \"{}\" echo %*\r\n", log.display()),
    )
    .unwrap();
    let path = bin_dir.to_str().unwrap().to_owned();
    let s = Server::start_with(&[
        ("PATH", &path),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD"),
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "500"),
    ]);
    see(&s, "app:t1").await;
    let mut c = s.client("ui", "c").await;
    let id = c
        .send_req("agent.fill", json!({"agent": "app:t1", "text": "hello"}))
        .await;
    let f = prompt_file(&s, "box", "");
    let (ec, r) = editor_call(&s, "app:t1", &f).await;
    assert_eq!(result(&r), &json!({"write": "hello"}));
    drop(ec);
    assert_eq!(result(&c.res(id).await), &json!({}));
    // The press may still be running when the delivery completes.
    let end = Instant::now() + WAIT;
    while !log.exists() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let calls = std::fs::read_to_string(&log).unwrap();
    // Batch files get cmd.exe's own escaping: assert loosely.
    assert!(
        calls.contains("terminal.send_key") && calls.contains("ctrl-g"),
        "{calls}"
    );
}

// ---- real round trip -------------------------------------------------------

const AGENT: &str = "term:a1";

/// Run the real `agents-bridge-gedit.exe` the way an agent would.
fn run_gedit(w: &World, gedit: &Path, file: &Path) -> bool {
    let c = w.cmd(
        gedit,
        &[file.to_str().unwrap()],
        &[
            ("AGENTS_BRIDGE_AGENT", AGENT),
            ("AGENTS_BRIDGE_FALLBACK_EDITOR", "ok"),
        ],
    );
    bounded_output(c).status.success()
}

#[tokio::test]
async fn editor_round_trip_fill_lands_in_file() {
    let server = Server::start();
    // World whose state dir is the server's.
    let mut w = World::new();
    w.state = server.dir.clone();
    w.stub("ok", 0);
    let gedit = w.gedit_exe(&server.tmp.path().join("bin"));
    let prompt = server.tmp.path().join("prompt.md");
    std::fs::write(&prompt, "").unwrap();

    let mut drv = server.client("driver", "fake-term").await;
    drv.ok("driver.register", json!({"agents": [AGENT]})).await;
    drv.timeout = Duration::from_secs(60);
    let w = std::sync::Arc::new(w);
    let (w2, g2, p2) = (w.clone(), gedit.clone(), prompt.clone());
    let task = tokio::spawn(async move {
        while let Some(req) = drv
            .next_where(|m| m["t"] == "req" && m["op"] == "driver.press")
            .await
        {
            drv.reply(&req, json!({})).await;
            if req["args"]["key"] == "editor" {
                let (w3, g3, p3) = (w2.clone(), g2.clone(), p2.clone());
                let ok = tokio::task::spawn_blocking(move || run_gedit(&w3, &g3, &p3))
                    .await
                    .unwrap();
                assert!(ok, "editor command failed");
            }
        }
    });

    // Make the agent "editor seen": no pending job -> fallback, file untouched.
    std::fs::write(&prompt, "untouched").unwrap();
    let (w3, g3, p3) = (w.clone(), gedit.clone(), prompt.clone());
    assert!(
        tokio::task::spawn_blocking(move || run_gedit(&w3, &g3, &p3))
            .await
            .unwrap()
    );
    assert_eq!(std::fs::read_to_string(&prompt).unwrap(), "untouched");

    let mut ui = server.client("ui", "ui").await;
    ui.timeout = Duration::from_secs(15);
    ui.ok("subscribe", json!({"agent": AGENT})).await;
    let r = ui
        .ok("agent.fill", json!({"agent": AGENT, "text": "hello"}))
        .await;
    assert_eq!(r, json!({}));
    assert_eq!(std::fs::read_to_string(&prompt).unwrap(), "hello");
    task.abort();
}
