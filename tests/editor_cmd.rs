//! Editor command (`agents-bridge-gedit`): key derivation, wire exchange with a
//! fake server, write-then-close, and the fallback chain.
//!
//! Hermetic: the binary always runs under `env_clear()` with a PATH holding
//! only stub scripts, so no real editor or server is ever reached.
#![cfg(unix)]

mod common;

use common::{bin, wait_disc, KillOnDrop};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Fallback that is a shell builtin (no exec of a fresh script, which macOS
/// scans slowly on first run), so timing assertions measure only our code.
const FAST_FALLBACK: (&str, &str) = ("AGENTS_BRIDGE_FALLBACK_EDITOR", "exit 5 #");

const NO_EDITOR_MSG: &str =
    "agents-bridge: no editor to fall back to; set AGENTS_BRIDGE_FALLBACK_EDITOR";

/// Writing an executable and exec'ing it must not overlap with another
/// thread's fork: a forked child briefly inherits the open write fd, and
/// exec'ing the file meanwhile fails with ETXTBSY. Writers take this lock
/// exclusively; every spawn takes it shared, only for the spawn itself.
static SPAWN_LOCK: RwLock<()> = RwLock::new(());

/// Spawn `c` (holding the shared lock only while spawning) and collect output.
fn output_of(c: &mut Command) -> Output {
    let child = {
        let _g = SPAWN_LOCK.read().unwrap();
        c.spawn().unwrap()
    };
    child.wait_with_output().unwrap()
}

/// Temp world: state dir, stub PATH dir, HOME, work dir.
struct World {
    tmp: tempfile::TempDir,
    state: PathBuf,
    stubs: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let w = World {
            state: p.join("state"),
            stubs: p.join("stubs"),
            home: p.join("home"),
            work: p.join("work"),
            tmp,
        };
        for d in [&w.state, &w.stubs, &w.home, &w.work] {
            std::fs::create_dir_all(d).unwrap();
        }
        w
    }

    /// A stub editor that records its args (one per line) and exits `code`.
    fn stub(&self, name: &str, code: i32) {
        self.stub_body(name, &format!("exit {code}"));
    }

    fn stub_body(&self, name: &str, tail: &str) {
        let rec = self.rec_path(name);
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > '{}'\n{tail}\n",
            rec.display()
        );
        let path = self.stubs.join(name);
        let _g = SPAWN_LOCK.write().unwrap();
        std::fs::write(&path, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn rec_path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(format!("rec_{name}"))
    }

    /// Args the stub got, or None if it never ran.
    fn rec(&self, name: &str) -> Option<Vec<String>> {
        std::fs::read_to_string(self.rec_path(name))
            .ok()
            .map(|s| s.lines().map(str::to_owned).collect())
    }

    fn file(&self, name: &str, content: &str) -> PathBuf {
        let f = self.work.join(name);
        std::fs::write(&f, content).unwrap();
        f
    }

    fn write_bridge_json(&self, port: u16) {
        let v = json!({"pid": 1, "port": port, "token": "TOK", "version": "0.1.0",
            "protocol": {"major": 1, "minor": 0}});
        std::fs::write(self.state.join("bridge.json"), v.to_string()).unwrap();
    }

    /// Command for `exe` with a scrubbed environment.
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
            .env("HOME", &self.home)
            .current_dir(&self.work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            c.env(k, v);
        }
        c
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (Output, Duration) {
        let start = Instant::now();
        let out = output_of(&mut self.cmd(bin(), args, env));
        (out, start.elapsed())
    }

    /// Install `agents-bridge-gedit` (a copy of the binary) in `dir`.
    fn gedit_link(&self, dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let link = dir.join("agents-bridge-gedit");
        let _g = SPAWN_LOCK.write().unwrap();
        // Copy, never hardlink, the shared test binary: on macOS, exec'ing a binary
        // while other tests add and remove hardlinks to the same inode gets the
        // new process SIGKILLed before main runs.
        std::fs::copy(bin(), &link).unwrap();
        link
    }
}

enum Scenario {
    /// Reply to hello (ok or not) and to editor.call with the given line.
    Reply { hello_ok: bool, call: Value },
    /// Read both requests, then never answer.
    Hang,
    /// Answer `write`, wait for EOF, then record the file content.
    WriteCheck { file: PathBuf, text: String },
}

struct Fake {
    port: u16,
    lines: Arc<Mutex<Vec<String>>>,
    conns: Arc<AtomicUsize>,
    at_eof: Arc<Mutex<Option<String>>>,
}

impl Fake {
    fn start(scenario: Scenario) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake = Fake {
            port,
            lines: Arc::default(),
            conns: Arc::default(),
            at_eof: Arc::default(),
        };
        let (lines, conns, at_eof) = (fake.lines.clone(), fake.conns.clone(), fake.at_eof.clone());
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            conns.fetch_add(1, Ordering::SeqCst);
            serve_one(stream, scenario, lines, at_eof);
        });
        fake
    }

    fn requests(&self) -> Vec<Value> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn serve_one(
    stream: TcpStream,
    scenario: Scenario,
    lines: Arc<Mutex<Vec<String>>>,
    at_eof: Arc<Mutex<Option<String>>>,
) {
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut w = stream;
    // Read both requests before sending anything: proves they arrive together.
    for _ in 0..2 {
        let mut l = String::new();
        if reader.read_line(&mut l).unwrap_or(0) == 0 {
            return;
        }
        lines.lock().unwrap().push(l.trim().to_owned());
    }
    let hello = |ok: bool| {
        if ok {
            json!({"t":"res","id":1,"ok":true,"result":{}})
        } else {
            json!({"t":"res","id":1,"ok":false,"error":{"code":"bad_token","message":"no"}})
        }
    };
    let mut send = |v: Value| {
        let _ = writeln!(w, "{v}");
    };
    match scenario {
        Scenario::Reply { hello_ok, call } => {
            // Noise the client must ignore.
            send(json!({"t":"evt","name":"x"}));
            send(hello(hello_ok));
            if hello_ok {
                send(call);
            }
            let mut rest = Vec::new();
            let _ = reader.read_to_end(&mut rest);
        }
        Scenario::Hang => {
            let mut rest = Vec::new();
            let _ = reader.read_to_end(&mut rest);
        }
        Scenario::WriteCheck { file, text } => {
            send(hello(true));
            send(json!({"t":"res","id":2,"ok":true,"result":{"write":text}}));
            let mut rest = Vec::new();
            let _ = reader.read_to_end(&mut rest);
            *at_eof.lock().unwrap() = Some(std::fs::read_to_string(file).unwrap_or_default());
        }
    }
}

fn ok2(result: Value) -> Value {
    json!({"t":"res","id":2,"ok":true,"result":result})
}

fn reply(result: Value) -> Scenario {
    Scenario::Reply {
        hello_ok: true,
        call: ok2(result),
    }
}

fn canon(p: &str) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

// ---- 3.1 mode selection ----

#[test]
fn gedit_name_selects_editor_mode() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("p.md", "x");
    let link = w.gedit_link(&w.tmp.path().join("bin"));
    let out = output_of(&mut w.cmd(&link, &[f.to_str().unwrap()], &[]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(w.rec("vi").unwrap(), vec![f.to_string_lossy().into_owned()]);
}

#[test]
fn gedit_extra_args_are_ignored() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("p.md", "x");
    let link = w.gedit_link(&w.tmp.path().join("bin"));
    let out = output_of(&mut w.cmd(&link, &["+12", f.to_str().unwrap()], &[]));
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(w.rec("vi").unwrap(), vec![f.to_string_lossy().into_owned()]);
}

#[test]
fn editor_subcommand_ignores_extra_args() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let (out, _) = w.run(&["editor", "+12", f.to_str().unwrap()], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(w.rec("vi").unwrap(), vec![f.to_string_lossy().into_owned()]);
}

#[test]
fn relative_file_becomes_absolute() {
    let w = World::new();
    w.stub("vi", 0);
    w.file("rel.md", "x");
    let (out, _) = w.run(&["editor", "rel.md"], &[]);
    assert_eq!(out.status.code(), Some(0));
    let got = w.rec("vi").unwrap();
    assert_eq!(got.len(), 1);
    assert!(Path::new(&got[0]).is_absolute(), "{got:?}");
    assert_eq!(
        canon(&got[0]),
        canon(w.work.join("rel.md").to_str().unwrap())
    );
}

#[test]
fn editor_without_args_prints_usage() {
    let w = World::new();
    let (out, _) = w.run(&["editor"], &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage"));
}

// ---- 3.2 key derivation and server exchange ----

fn agent_seen(env: &[(&str, &str)]) -> String {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let fake = Fake::start(reply(json!({"opened": true})));
    w.write_bridge_json(fake.port);
    let (out, _) = w.run(&["editor", f.to_str().unwrap()], env);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(w.rec("vi").is_none(), "no fallback expected");
    let reqs = fake.requests();
    assert_eq!(reqs[1]["op"], "editor.call");
    assert_eq!(reqs[1]["args"]["file"], f.to_str().unwrap());
    reqs[1]["args"]["agent"].as_str().unwrap().to_owned()
}

#[test]
fn key_herdr_pane_inside_herdr_app() {
    assert_eq!(
        agent_seen(&[("HERDR_PANE_ID", "p1"), ("HC_TERMINAL_ID", "t1")]),
        "herdr:p1"
    );
}

#[test]
fn key_scoped_and_precedence() {
    assert_eq!(
        agent_seen(&[("HERDR_PANE_ID", "p1"), ("HERDR_SOCKET_PATH", "/s/h.sock")]),
        "herdr:p1@/s/h.sock"
    );
    assert_eq!(
        agent_seen(&[
            ("HC_TERMINAL_ID", "t1"),
            ("HC_TERMINAL_SOCKET", "/s/t.sock")
        ]),
        "app:t1@/s/t.sock"
    );
    assert_eq!(agent_seen(&[("HC_TERMINAL_ID", "t1")]), "app:t1");
    assert_eq!(
        agent_seen(&[("AGENTS_BRIDGE_AGENT", "custom:1"), ("HERDR_PANE_ID", "p1")]),
        "custom:1"
    );
    // Empty variables count as unset.
    assert_eq!(
        agent_seen(&[
            ("AGENTS_BRIDGE_AGENT", ""),
            ("HERDR_PANE_ID", "p1"),
            ("HERDR_SOCKET_PATH", "")
        ]),
        "herdr:p1"
    );
}

#[test]
fn hello_and_call_have_expected_shape() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let fake = Fake::start(reply(json!({"read": true})));
    w.write_bridge_json(fake.port);
    let (out, _) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("AGENTS_BRIDGE_AGENT", "a")],
    );
    assert_eq!(out.status.code(), Some(0));
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["id"], 1);
    assert_eq!(reqs[0]["op"], "hello");
    assert_eq!(reqs[0]["args"]["role"], "editor-call");
    assert_eq!(reqs[0]["args"]["name"], "agents-bridge-editor");
    assert_eq!(reqs[0]["args"]["token"], "TOK");
    assert_eq!(reqs[0]["args"]["version"], json!({"major":1,"minor":0}));
    assert_eq!(reqs[1]["id"], 2);
}

#[test]
fn no_key_runs_fallback_without_contacting_server() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let fake = Fake::start(reply(json!({"opened": true})));
    w.write_bridge_json(fake.port);
    let (out, _) = w.run(&["editor", f.to_str().unwrap()], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(w.rec("vi").is_some());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

fn assert_state_untouched(w: &World) {
    let bj = w.state.join("bridge.json");
    // Only a pre-written bridge.json may exist; no lock file, no new server.
    let names: Vec<_> = std::fs::read_dir(&w.state)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "bridge.json")
        .collect();
    assert!(names.is_empty(), "state dir gained {names:?}");
    if let Ok(s) = std::fs::read_to_string(bj) {
        assert!(s.contains("\"pid\":1,"), "bridge.json rewritten: {s}");
    }
}

#[test]
fn no_server_no_bridge_json_falls_back_fast() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let (out, took) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("AGENTS_BRIDGE_AGENT", "a"), FAST_FALLBACK],
    );
    assert_eq!(out.status.code(), Some(5));
    assert!(took < Duration::from_millis(3000), "took {took:?}");
    assert_state_untouched(&w);
}

#[test]
fn closed_port_falls_back_fast() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    w.write_bridge_json(port);
    let (out, took) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("AGENTS_BRIDGE_AGENT", "a"), FAST_FALLBACK],
    );
    assert_eq!(out.status.code(), Some(5));
    assert!(took < Duration::from_millis(3000), "took {took:?}");
    assert_state_untouched(&w);
}

#[test]
fn hung_server_falls_back_after_wait() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let fake = Fake::start(Scenario::Hang);
    w.write_bridge_json(fake.port);
    let (out, took) = w.run(
        &["editor", f.to_str().unwrap()],
        &[
            ("AGENTS_BRIDGE_AGENT", "a"),
            FAST_FALLBACK,
            ("AGENTS_BRIDGE_TEST_EDITOR_WAIT_MS", "300"),
        ],
    );
    assert_eq!(out.status.code(), Some(5));
    assert!(took >= Duration::from_millis(300), "took {took:?}");
    assert!(took < Duration::from_secs(5), "took {took:?}");
    assert_eq!(fake.requests().len(), 2);
}

#[test]
fn write_then_close_after_file_is_written() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "old content that is longer");
    let fake = Fake::start(Scenario::WriteCheck {
        file: f.clone(),
        text: "hello".into(),
    });
    w.write_bridge_json(fake.port);
    let (out, _) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("AGENTS_BRIDGE_AGENT", "a")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(w.rec("vi").is_none());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello");
    // Wait for the fake to see EOF and record what the file held then.
    let end = Instant::now() + Duration::from_secs(5);
    while fake.at_eof.lock().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fake.at_eof.lock().unwrap().as_deref(), Some("hello"));
}

#[test]
fn write_failure_exits_1_with_message() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.work.join("no-such-dir").join("f");
    let fake = Fake::start(reply(json!({"write": "x"})));
    w.write_bridge_json(fake.port);
    let (out, _) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("AGENTS_BRIDGE_AGENT", "a")],
    );
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.starts_with("agents-bridge: cannot write "), "{err}");
    assert!(w.rec("vi").is_none());
}

#[test]
fn read_and_opened_leave_file_alone() {
    for answer in [json!({"read": true}), json!({"opened": true})] {
        let w = World::new();
        w.stub("vi", 0);
        let f = w.file("f", "keep");
        let fake = Fake::start(reply(answer));
        w.write_bridge_json(fake.port);
        let (out, _) = w.run(
            &["editor", f.to_str().unwrap()],
            &[("AGENTS_BRIDGE_AGENT", "a")],
        );
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "keep");
        assert!(w.rec("vi").is_none());
    }
}

#[test]
fn fallback_answer_error_reply_and_failed_hello_run_fallback() {
    let scenarios = vec![
        reply(json!({"fallback": true})),
        Scenario::Reply {
            hello_ok: true,
            call: json!({"t":"res","id":2,"ok":false,"error":{"code":"x","message":"y"}}),
        },
        Scenario::Reply {
            hello_ok: false,
            call: ok2(json!({"opened": true})),
        },
        reply(json!({"weird": 1})),
    ];
    for s in scenarios {
        let w = World::new();
        w.stub("vi", 0);
        let f = w.file("f", "keep");
        let fake = Fake::start(s);
        w.write_bridge_json(fake.port);
        let (out, _) = w.run(
            &["editor", f.to_str().unwrap()],
            &[("AGENTS_BRIDGE_AGENT", "a")],
        );
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(w.rec("vi").unwrap(), vec![f.to_string_lossy().into_owned()]);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "keep");
    }
}

// ---- 3.3 fallback chain ----

#[test]
fn editor_pointing_at_us_is_skipped() {
    let w = World::new();
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let (out, _) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("EDITOR", "/usr/local/bin/agents-bridge-gedit")],
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(w.rec("vi").is_some());
}

#[test]
fn fallback_editor_with_args() {
    let w = World::new();
    w.stub("stubcode", 0);
    w.stub("vi", 0);
    let f = w.file("f", "x");
    let (out, _) = w.run(
        &["editor", f.to_str().unwrap()],
        &[("AGENTS_BRIDGE_FALLBACK_EDITOR", "stubcode -w")],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        w.rec("stubcode").unwrap(),
        vec!["-w".to_owned(), f.to_string_lossy().into_owned()]
    );
    assert!(w.rec("vi").is_none());
}

#[test]
fn missing_editor_tries_next_candidate() {
    let w = World::new();
    w.stub("stubnano", 0);
    let f = w.file("f", "x");
    let (out, _) = w.run(
        &["editor", f.to_str().unwrap()],
        &[
            ("AGENTS_BRIDGE_FALLBACK_EDITOR", "nosuch-editor"),
            ("VISUAL", "stubnano"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(w.rec("stubnano").is_some());
}

#[test]
fn nothing_to_run_reports_and_exits_1() {
    let w = World::new();
    let f = w.file("f", "x");
    let (out, _) = w.run(&["editor", f.to_str().unwrap()], &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .trim()
            .ends_with(NO_EDITOR_MSG),
        "{out:?}"
    );
}

#[test]
fn exit_code_passes_through() {
    let w = World::new();
    w.stub("vi", 3);
    let f = w.file("f", "x");
    let (out, _) = w.run(&["editor", f.to_str().unwrap()], &[]);
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn killed_by_signal_gives_128() {
    let w = World::new();
    w.stub_body("vi", "kill -9 $$");
    let f = w.file("f", "x");
    let (out, _) = w.run(&["editor", f.to_str().unwrap()], &[]);
    assert_eq!(out.status.code(), Some(128));
}

/// dash (Linux `/bin/sh`) forks for `sh -c` and reports an editor killed by
/// SIGKILL as exit 137; that must read as a signal death too.
#[test]
fn shell_reported_signal_exit_gives_128() {
    let w = World::new();
    w.stub_body("vi", "exit 137");
    let f = w.file("f", "x");
    let (out, _) = w.run(&["editor", f.to_str().unwrap()], &[]);
    assert_eq!(out.status.code(), Some(128));
}

// ---- 3.4 discovery names the entry point; install script ----

fn spawn_serve_from(w: &World, exe: &Path) -> KillOnDrop {
    let mut c = w.cmd(
        exe,
        &["serve"],
        &[("AGENTS_BRIDGE_TEST_BUNDLE_ROOT", w.stubs.to_str().unwrap())],
    );
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let _g = SPAWN_LOCK.read().unwrap();
    KillOnDrop(c.spawn().unwrap())
}

#[test]
fn discovery_editor_field_follows_link() {
    let w = World::new();
    let dir = w.tmp.path().join("inst");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("agents-bridge");
    {
        let _g = SPAWN_LOCK.write().unwrap();
        std::fs::copy(bin(), &exe).unwrap();
    }

    let s = spawn_serve_from(&w, &exe);
    let d = wait_disc(&w.state, None, Duration::from_secs(5)).expect("bridge.json");
    assert!(d.raw.get("editor").is_none(), "{}", d.raw);
    drop(s);
    let _ = std::fs::remove_file(w.state.join("bridge.json"));

    let link = dir.join("agents-bridge-gedit");
    std::fs::hard_link(&exe, &link).unwrap();
    let s = spawn_serve_from(&w, &exe);
    let d = wait_disc(&w.state, None, Duration::from_secs(5)).expect("bridge.json");
    let got = d.raw["editor"].as_str().expect("editor field");
    assert_eq!(canon(got), canon(link.to_str().unwrap()));
    drop(s);
}

#[test]
fn install_script_installs_pair_and_discovery_sees_it() {
    let w = World::new();
    let prefix = w.tmp.path().join("prefix");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
    let out = Command::new("/bin/sh")
        .arg(&script)
        .args(["--bin", bin(), "--prefix", prefix.to_str().unwrap()])
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .env("HOME", &w.home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let gedit = prefix.join("bin/agents-bridge-gedit");
    let main = prefix.join("bin/agents-bridge");
    assert!(
        stdout.contains(&format!("export EDITOR={}", gedit.display())),
        "{stdout}"
    );
    let (a, b) = (
        std::fs::metadata(&main).unwrap(),
        std::fs::metadata(&gedit).unwrap(),
    );
    assert!(a.ino() == b.ino() || std::fs::read(&main).unwrap() == std::fs::read(&gedit).unwrap());
    assert!(a.mode() & 0o111 != 0 && b.mode() & 0o111 != 0);

    let s = spawn_serve_from(&w, &main);
    let d = wait_disc(&w.state, None, Duration::from_secs(5)).expect("bridge.json");
    assert_eq!(
        canon(d.raw["editor"].as_str().unwrap()),
        canon(gedit.to_str().unwrap())
    );
    drop(s);

    // Reinstall over an existing install works too.
    let again = Command::new("/bin/sh")
        .arg(&script)
        .args(["--bin", bin(), "--prefix", prefix.to_str().unwrap()])
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .env("HOME", &w.home)
        .output()
        .unwrap();
    assert!(again.status.success(), "{again:?}");
}
