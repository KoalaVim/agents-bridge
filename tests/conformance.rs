//! SPEC.md section 13: one test per conformance item, on every platform.
//!
//! Compact re-statements of behaviour covered in depth elsewhere. Editor
//! command tests are hermetic: `env_clear()`, PATH = a dir of stubs, a temp
//! state dir; no real editor or real state dir is ever touched.

mod common;
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::RwLock;
use std::time::{Duration, Instant};

const AGENT: &str = "nvim:1";

// ---------------------------------------------------------------------------
// Editor-command harness.
// ---------------------------------------------------------------------------

/// Writing an executable and exec'ing it must not overlap another thread's
/// fork (a forked child briefly inherits the write fd; exec then fails with
/// ETXTBSY). Writers take this exclusively, spawns take it shared.
static SPAWN_LOCK: RwLock<()> = RwLock::new(());

fn output_of(c: &mut Command) -> Output {
    let child = {
        let _g = SPAWN_LOCK.read().unwrap();
        c.spawn().unwrap()
    };
    child.wait_with_output().unwrap()
}

/// The OS default editor candidate, the last in the fallback chain.
const DEFAULT_EDITOR: &str = if cfg!(windows) { "notepad" } else { "vi" };

/// The 500 ms connect timeout plus process start-up (the editor command, then
/// the stub editor through `sh` or `cmd`), with slack for slow CI runners.
/// The same bound on every OS: a refused loopback connect that takes seconds
/// on Windows is still cut off by the 500 ms connect timeout.
const FALLBACK_BOUND: Duration = Duration::from_secs(3);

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

    fn rec_path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(format!("rec_{name}"))
    }

    /// A stub editor on PATH that records its first two args, then (on
    /// Windows) `SystemRoot`, `ComSpec` and `PATHEXT`, one per line, and
    /// exits `code`. `/bin/sh` script (0755) on unix, `.cmd` on Windows.
    fn stub(&self, name: &str, code: i32) {
        let rec = self.rec_path(name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let body = format!(
                "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > '{}'\nexit {code}\n",
                rec.display()
            );
            let path = self.stubs.join(name);
            let _g = SPAWN_LOCK.write().unwrap();
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(windows)]
        {
            let body = format!(
                "@echo off\r\n> \"{r}\" echo({a}\r\n>> \"{r}\" echo({b}\r\n\
                 >> \"{r}\" echo(SR=%SystemRoot%\r\n>> \"{r}\" echo(CS=%ComSpec%\r\n\
                 >> \"{r}\" echo(PE=%PATHEXT%\r\nexit /b {code}\r\n",
                r = rec.display(),
                a = "%~1",
                b = "%~2",
            );
            std::fs::write(self.stubs.join(format!("{name}.cmd")), body).unwrap();
        }
    }

    /// Lines the stub recorded, or None if it never ran.
    fn rec(&self, name: &str) -> Option<Vec<String>> {
        let s = std::fs::read_to_string(self.rec_path(name)).ok()?;
        let mut v: Vec<String> = s.lines().map(|l| l.trim_end().to_owned()).collect();
        while v.last().is_some_and(String::is_empty) {
            v.pop();
        }
        Some(v)
    }

    fn file(&self, name: &str) -> PathBuf {
        let f = self.work.join(name);
        std::fs::write(&f, "x").unwrap();
        f
    }

    fn write_bridge_json(&self, port: u16) {
        let v = json!({"pid": 1, "port": port, "token": "TOK", "version": "0.1.0",
            "protocol": {"major": 1, "minor": 0}});
        std::fs::write(self.state.join("bridge.json"), v.to_string()).unwrap();
    }

    /// Install a copy of the binary under `name` in the work dir.
    fn copy_bin(&self, name: &str) -> PathBuf {
        let dest = self.work.join(name);
        let _g = SPAWN_LOCK.write().unwrap();
        std::fs::copy(bin(), &dest).unwrap();
        dest
    }

    /// Scrubbed environment: PATH is the stub dir only. Windows gets back
    /// what it needs (sockets need `SystemRoot`; `cmd` needs `ComSpec`).
    fn cmd(
        &self,
        exe: impl AsRef<std::ffi::OsStr>,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Command {
        let mut c = Command::new(exe);
        c.args(args)
            .env_clear()
            .env("AGENTS_BRIDGE_DIR", &self.state)
            .env("PATH", &self.stubs)
            .current_dir(&self.work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for var in ["SystemRoot", "windir", "ComSpec", "PATHEXT", "HOME"] {
            if let Some(v) = std::env::var_os(var) {
                c.env(var, v);
            }
        }
        if cfg!(unix) {
            c.env("HOME", &self.work);
        }
        for (k, v) in env {
            c.env(k, v);
        }
        c
    }

    fn run_editor(&self, file: &Path, env: &[(&str, &str)]) -> (Output, Duration) {
        let t = Instant::now();
        let out = output_of(&mut self.cmd(bin(), &["editor", file.to_str().unwrap()], env));
        (out, t.elapsed())
    }
}

// ---------------------------------------------------------------------------
// Driver / exchange helpers.
// ---------------------------------------------------------------------------

/// A driver for `AGENT` answering every `driver.press`; `fail_editor` makes
/// the `editor` press fail. Dropping the returned handle's task ends it.
async fn driver(s: &Server, fail_editor: bool) -> tokio::task::JoinHandle<()> {
    let mut c = s.client("driver", "drv").await;
    c.ok("driver.register", json!({"agents": [AGENT]})).await;
    c.timeout = Duration::from_secs(120);
    tokio::spawn(async move {
        while let Some(req) = c
            .next_where(|m| m["t"] == "req" && m["op"] == "driver.press")
            .await
        {
            if fail_editor && req["args"]["key"] == "editor" {
                c.reply_err(&req, "unavailable").await;
            } else {
                c.reply(&req, json!({})).await;
            }
        }
    })
}

fn prompt_file(s: &Server, name: &str, text: &str) -> String {
    let p = s.tmp.path().join(name);
    std::fs::write(&p, text).unwrap();
    p.to_str().unwrap().to_owned()
}

async fn editor_call(s: &Server, file: &str) -> (Client, Value) {
    let mut c = s.client("editor-call", "ec").await;
    let r = c
        .req("editor.call", json!({"agent": AGENT, "file": file}))
        .await;
    (c, r)
}

/// Make `AGENT` editor-seen (nothing pending, nobody listening -> fallback).
async fn see(s: &Server) {
    let f = prompt_file(s, "seen", "");
    let (_c, r) = editor_call(s, &f).await;
    assert_eq!(result(&r), &json!({"fallback": true}));
}

fn host(s: &Server) -> String {
    format!("127.0.0.1:{}", s.port())
}

// ---------------------------------------------------------------------------
// 13. Conformance
// ---------------------------------------------------------------------------

/// "The server binds only to 127.0.0.1. `bridge.json` is written after the
/// bind and is 0600 on unix."
#[tokio::test]
async fn c01_binds_loopback_only_and_bridge_json_after_bind() {
    let s = Server::start();
    // bridge.json exists, so the port it names must already accept.
    let d = read_disc(&s.dir).expect("bridge.json");
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", d.port))
        .await
        .is_ok());
    // Not bound on IPv6 loopback (nor, by extension, a wildcard).
    let v6 = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(("::1", d.port)),
    )
    .await;
    assert!(
        !matches!(v6, Ok(Ok(_))),
        "server accepts connections on ::1"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(s.dir.join("bridge.json")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
}

/// "A second `serve` exits 0 while the first holds the lock."
#[tokio::test]
async fn c02_second_serve_exits_zero() {
    let s = Server::start();
    let before = std::fs::read(s.dir.join("bridge.json")).unwrap();
    let out = s.cli(&["serve"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(s.dir.join("bridge.json")).unwrap(), before);
    s.client("ui", "still-up").await;
}

/// "A wrong token is refused on both protocols."
#[tokio::test]
async fn c03_wrong_token_refused_on_both_protocols() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c.req("hello", hello_args("not-the-token", "ui", "x")).await;
    assert_eq!(err_code(&r), "unauthorized");
    c.expect_closed().await;

    let h = host(&s);
    let bad = format!("Bearer {}x", s.token());
    let r = s
        .http_with(
            "GET",
            "/v1/stream?client=abc",
            &[("Host", &h), ("Authorization", &bad)],
            None,
        )
        .await;
    assert_eq!(r.status, 401);
}

/// "Any HTTP request with an `Origin` header is refused, as is one with a
/// foreign `Host`."
#[tokio::test]
async fn c04_origin_and_foreign_host_refused() {
    let s = Server::start();
    let (h, auth) = (host(&s), format!("Bearer {}", s.token()));
    let r = s
        .http_with(
            "GET",
            "/v1/stream?client=abc",
            &[
                ("Host", &h),
                ("Authorization", &auth),
                ("Origin", "http://localhost:3000"),
            ],
            None,
        )
        .await;
    assert_eq!(r.status, 403);
    let evil = format!("evil.example:{}", s.port());
    let r = s
        .http_with(
            "GET",
            "/v1/stream?client=abc",
            &[("Host", &evil), ("Authorization", &auth)],
            None,
        )
        .await;
    assert_eq!(r.status, 403);
}

/// "A different major version at `hello` is refused and the connection
/// closed."
#[tokio::test]
async fn c05_other_major_version_refused_and_closed() {
    let s = Server::start();
    let mut c = s.connect().await;
    let mut a = s.hello_args("ui", "x");
    a["version"] = json!({"major": 2, "minor": 0});
    let r = c.req("hello", a).await;
    assert_eq!(err_code(&r), "version");
    c.expect_closed().await;
}

/// "`draft.put` follows 6.2: equal text is idempotent, and a conflict
/// carries the current text and revision."
#[tokio::test]
async fn c06_draft_put_idempotent_and_conflict() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for (t, b) in [("x", 0), ("y", 1), ("a", 2)] {
        c.ok("draft.put", json!({"agent":"app:t1","text":t,"base":b}))
            .await;
    }
    // Equal text with a stale base: ok, same revision.
    let r = c
        .ok("draft.put", json!({"agent":"app:t1","text":"a","base":1}))
        .await;
    assert_eq!(r, json!({"text":"a","rev":3}));
    // Different text with a stale base: conflict with the current draft.
    let r = c
        .req("draft.put", json!({"agent":"app:t1","text":"b","base":2}))
        .await;
    assert_eq!(err_code(&r), "conflict");
    assert_eq!(r["error"]["data"], json!({"text":"a","rev":3}));
}

/// "An alias and its host key share one draft, and events carry the
/// canonical key."
#[tokio::test]
async fn c07_alias_shares_draft_and_events_use_canonical_key() {
    let s = Server::start();
    let mut p = s.client("plugin", "p").await;
    p.ok(
        "plugin.register",
        json!({"session":"session:s1","agent":"app:t1","ops":[]}),
    )
    .await;
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"session:s1"})).await;
    let mut c = s.client("ui", "c").await;
    c.ok(
        "draft.put",
        json!({"agent":"session:s1","text":"via alias","base":0}),
    )
    .await;
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(g["text"], "via alias");
    let g = c.ok("draft.get", json!({"agent":"session:s1"})).await;
    assert_eq!(
        (g["agent"].as_str(), g["text"].as_str()),
        (Some("app:t1"), Some("via alias"))
    );
    let ev = sub
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["text"] == "via alias")
        .await
        .expect("draft.changed");
    assert_eq!(ev["agent"], "app:t1");
}

/// "Two deliveries in a row arrive on consecutive editor calls."
#[tokio::test]
async fn c08_two_deliveries_on_consecutive_editor_calls() {
    let s = Server::start_with(&[
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "5000"),
        ("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS", "10000"),
    ]);
    let _d = driver(&s, false).await;
    see(&s).await;
    let mut c = s.client("ui", "c").await;
    let a = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "one"}))
        .await;
    let b = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "two"}))
        .await;
    let f = prompt_file(&s, "box", "");
    let (ec, r) = editor_call(&s, &f).await;
    assert_eq!(result(&r), &json!({"write": "one"}));
    drop(ec);
    assert_eq!(result(&c.res(a).await), &json!({}));
    let (ec, r) = editor_call(&s, &f).await;
    assert_eq!(result(&r), &json!({"write": "two"}));
    drop(ec);
    assert_eq!(result(&c.res(b).await), &json!({}));
}

/// "An expired delivery is in history and `expired` is emitted."
#[tokio::test]
async fn c09_expired_delivery_in_history_and_event_emitted() {
    let s = Server::start_with(&[
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "500"),
        ("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS", "3000"),
    ]);
    let _d = driver(&s, false).await;
    see(&s).await;
    let mut u = s.client("ui", "ui").await;
    u.ok("subscribe", json!({"agent": AGENT})).await;
    let mut c = s.client("ui", "c").await;
    // Nobody opens the editor within the round trip.
    let r = c
        .req("agent.fill", json!({"agent": AGENT, "text": "lost"}))
        .await;
    assert_eq!(err_code(&r), "expired");
    let ev = u.next_event("expired").await;
    assert_eq!(ev["data"], json!({"text": "lost"}));
    let h = c.ok("history.list", json!({"agent": AGENT})).await;
    assert_eq!(h["entries"][0]["text"], "lost");
    assert_eq!(h["entries"][0]["reason"], "expired");
}

/// "`editor.open` goes only to the claimant while a claim is held."
#[tokio::test]
async fn c10_editor_open_goes_only_to_the_claimant() {
    let s = Server::start_with(&[
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "5000"),
        ("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS", "10000"),
    ]);
    let _d = driver(&s, false).await;
    let mut nv = s.client("editor", "nv").await;
    nv.ok("subscribe", json!({"agent": AGENT})).await;
    nv.ok("editor.claim", json!({"agent": AGENT})).await;
    let mut other = s.client("editor", "other").await;
    other.ok("subscribe", json!({"agent": AGENT})).await;
    let f = prompt_file(&s, "box", "typed so far");
    let (_ec, r) = editor_call(&s, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    let ev = nv.next_event("editor.open").await;
    assert_eq!(ev["data"]["text"], "typed so far");
    other
        .expect_no_event("editor.open", Duration::from_millis(500))
        .await;
}

/// "The editor command falls back within about 500 ms when no server is
/// running."
#[test]
fn c11_editor_command_falls_back_fast_without_a_server() {
    for case in ["no-bridge-json", "closed-port"] {
        let w = World::new();
        w.stub(DEFAULT_EDITOR, 0);
        let f = w.file("f");
        if case == "closed-port" {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            w.write_bridge_json(port);
        }
        // The 500 ms connect timeout plus process start-up, with slack. Best
        // of three: one process start can stall under a loaded parallel run,
        // which says nothing about the fallback path itself.
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let (out, took) = w.run_editor(&f, &[("AGENTS_BRIDGE_AGENT", "a")]);
            assert_eq!(out.status.code(), Some(0), "{case}: {out:?}");
            assert!(w.rec(DEFAULT_EDITOR).is_some(), "{case}: fallback ran");
            best = best.min(took);
            if best < FALLBACK_BOUND {
                break;
            }
        }
        assert!(best < FALLBACK_BOUND, "{case}: best of 3 took {best:?}");
    }
}

/// "The editor command never runs itself through `$VISUAL` or `$EDITOR`."
#[test]
fn c12_editor_command_never_runs_itself_through_visual_or_editor() {
    let w = World::new();
    w.stub("realed", 0);
    w.stub(DEFAULT_EDITOR, 0);
    let me = w.copy_bin(&format!("agents-bridge{}", std::env::consts::EXE_SUFFIX));
    let me = format!("{} editor", me.display());
    let me = me.as_str();
    let f = w.file("f");
    // VISUAL points at us: skipped. EDITOR is the first real candidate, so
    // the OS default must not run.
    let (out, _) = w.run_editor(&f, &[("VISUAL", me), ("EDITOR", "realed")]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(w.rec("realed").is_some(), "EDITOR candidate ran");
    assert!(w.rec(DEFAULT_EDITOR).is_none(), "default ran after EDITOR");
    // Both point at us: skipped, and the default runs (no recursion).
    let w = World::new();
    w.stub(DEFAULT_EDITOR, 0);
    let me = w.copy_bin(&format!("agents-bridge{}", std::env::consts::EXE_SUFFIX));
    let me = format!("{} editor", me.display());
    let me = me.as_str();
    let f = w.file("f");
    let (out, _) = w.run_editor(&f, &[("VISUAL", me), ("EDITOR", me)]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(w.rec(DEFAULT_EDITOR).is_some());
}

/// "The editor command honours `/bin/sh` on unix and `cmd` on Windows."
/// (unix: shell syntax in the fallback command.)
#[cfg(unix)]
#[test]
fn c13_editor_command_honours_bin_sh() {
    let w = World::new();
    let f = w.file("f");
    let rec = w.tmp.path().join("shell-rec");
    // A redirection and a trailing comment only a POSIX shell understands.
    let cmd = format!("echo shell-ok > '{}' #", rec.display());
    let (out, _) = w.run_editor(&f, &[("AGENTS_BRIDGE_FALLBACK_EDITOR", &cmd)]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(std::fs::read_to_string(&rec).unwrap().trim(), "shell-ok");
    // The exit code comes through.
    let (out, _) = w.run_editor(&f, &[("AGENTS_BRIDGE_FALLBACK_EDITOR", "exit 5 #")]);
    assert_eq!(out.status.code(), Some(5));
}

/// "The editor command honours `/bin/sh` on unix and `cmd` on Windows."
/// (Windows: a `.cmd` stub on PATH, run through `cmd /d /s /c`.)
#[cfg(windows)]
#[test]
fn c13_editor_command_honours_cmd() {
    let w = World::new();
    w.stub("stubed", 0);
    let f = w.file("f");
    let (out, _) = w.run_editor(&f, &[("AGENTS_BRIDGE_FALLBACK_EDITOR", "stubed -w")]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let rec = w.rec("stubed").expect("stub ran");
    assert_eq!(rec[0], "-w");
    assert_eq!(rec[1], f.to_string_lossy());
    // The child keeps the variables cmd and sockets need.
    for key in ["SR=", "CS=", "PE="] {
        let line = rec
            .iter()
            .find(|l| l.starts_with(key))
            .unwrap_or_else(|| panic!("{rec:?}"));
        assert!(line.len() > key.len(), "child lost {key}: {rec:?}");
    }
    // The exit code comes through.
    w.stub("failing", 7);
    let (out, _) = w.run_editor(&f, &[("AGENTS_BRIDGE_FALLBACK_EDITOR", "failing")]);
    assert_eq!(out.status.code(), Some(7), "{out:?}");
}

/// "`bridge.json`'s `editor` value, run the way an agent runs `$EDITOR`
/// (through `sh` on unix, `cmd` on Windows, the file appended), runs the
/// editor command."
#[tokio::test]
async fn c14_bridge_json_editor_value_runs_the_editor_command() {
    let s = Server::start();
    let d: Value = serde_json::from_slice(&std::fs::read(s.dir.join("bridge.json")).unwrap())
        .expect("bridge.json");
    let editor = d["editor"].as_str().expect("editor field").to_owned();
    assert!(editor.ends_with(" editor"), "{editor}");
    let w = World::new();
    w.stub(DEFAULT_EDITOR, 0);
    let f = w.file("f");
    let fs = f.to_str().unwrap();
    #[cfg(unix)]
    let mut c = w.cmd(
        "/bin/sh",
        &["-c", &format!("{editor} \"$@\""), "sh", fs],
        &[],
    );
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let comspec = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
        let mut c = w.cmd(comspec, &["/d", "/s", "/c"], &[]);
        c.raw_arg(format!("\"{editor} \"{fs}\"\""));
        c
    };
    // No agent key: the editor command falls back to the stub.
    let out = output_of(&mut c);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let rec = w
        .rec(DEFAULT_EDITOR)
        .expect("editor command ran the fallback");
    assert_eq!(rec[0], f.to_string_lossy());
}

/// "Drafts survive a restart."
#[tokio::test]
async fn c15_drafts_survive_a_restart() {
    let s = Server::start();
    let mut c = s.client("ui", "ui").await;
    c.ok(
        "draft.put",
        json!({"agent":"app:t1","text":"keep me","base":0}),
    )
    .await;
    drop(c);
    let s = s.restart();
    let mut c = s.client("ui", "ui").await;
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(
        (g["text"].as_str(), g["rev"].as_u64()),
        (Some("keep me"), Some(1))
    );
}

/// "JSON-lines and HTTP sessions receive identical events."
#[tokio::test]
async fn c16_jsonl_and_http_sessions_receive_identical_events() {
    let s = Server::start();
    let mut jl = s.client("ui", "jl").await;
    jl.ok("subscribe", json!({"agent": "app:t1"})).await;

    let mut st = s.stream("web").await;
    assert_eq!(st.status, 200);
    for (id, op, args) in [
        (
            1,
            "hello",
            json!({"version":{"major":1,"minor":0},"role":"ui","name":"web"}),
        ),
        (2, "subscribe", json!({"agent": "app:t1"})),
    ] {
        let r = s
            .rpc("web", json!({"t":"req","id":id,"op":op,"args":args}))
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        result(&r.json());
    }
    let mut w = s.client("ui", "writer").await;
    for (t, b) in [("one", 0), ("two", 1)] {
        w.ok("draft.put", json!({"agent":"app:t1","text":t,"base":b}))
            .await;
    }
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for _ in 0..2 {
        a.push(jl.next_event("draft.changed").await);
        b.push(st.next_event("draft.changed").await);
    }
    assert_eq!(a, b);
    assert_eq!(a[1]["data"]["text"], "two");
}
