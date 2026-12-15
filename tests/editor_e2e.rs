//! End to end editor path: a fake agent (prompt box file + driver client)
//! running the REAL editor command (`agents-bridge-gedit`) against a real
//! server.
#![cfg(unix)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

const AGENT: &str = "term:a1";

/// Run the real editor command the way an agent would; true on exit 0.
fn run_editor(gedit: &Path, state: &Path, empty: &Path, file: &Path) -> bool {
    Command::new(gedit)
        .arg(file)
        .env_clear()
        .env("AGENTS_BRIDGE_DIR", state)
        .env("AGENTS_BRIDGE_AGENT", AGENT)
        .env("PATH", empty)
        .env("AGENTS_BRIDGE_FALLBACK_EDITOR", "exit 0 #")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run editor command")
        .success()
}

/// What the fake agent observed.
#[derive(Default)]
struct Seen {
    /// Prompt box content after each editor-command run.
    after_editor: Vec<String>,
    /// "submitted: <box>" per enter press.
    submitted: Vec<String>,
}

struct World {
    server: Server,
    prompt: PathBuf,
    seen: Arc<Mutex<Seen>>,
    gedit: PathBuf,
    empty: PathBuf,
    task: JoinHandle<()>,
}

impl World {
    async fn start() -> World {
        let server = Server::start();
        let tmp = server.tmp.path();
        let empty = tmp.join("empty-path");
        let bindir = tmp.join("bin");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bindir).unwrap();
        let gedit = bindir.join("agents-bridge-gedit");
        // Copy, never hardlink, the shared test binary: on macOS, exec'ing a binary
        // while other tests add and remove hardlinks to the same inode gets the
        // new process SIGKILLed before main runs.
        std::fs::copy(bin(), &gedit).unwrap();
        let prompt = tmp.join("prompt.md");
        std::fs::write(&prompt, "").unwrap();

        let mut drv = server.client("driver", "fake-term").await;
        drv.ok("driver.register", json!({"agents": [AGENT]})).await;
        drv.timeout = Duration::from_secs(60);
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let (s, p, g, e, st) = (
            seen.clone(),
            prompt.clone(),
            gedit.clone(),
            empty.clone(),
            server.dir.clone(),
        );
        let task = tokio::spawn(async move {
            while let Some(req) = drv
                .next_where(|m| m["t"] == "req" && m["op"] == "driver.press")
                .await
            {
                assert_eq!(req["args"]["agent"], AGENT);
                drv.reply(&req, json!({})).await;
                match req["args"]["key"].as_str().unwrap() {
                    "editor" => {
                        let (g2, e2, st2, p2) = (g.clone(), e.clone(), st.clone(), p.clone());
                        let ok =
                            tokio::task::spawn_blocking(move || run_editor(&g2, &st2, &e2, &p2))
                                .await
                                .unwrap();
                        assert!(ok, "editor command failed");
                        let now = std::fs::read_to_string(&p).unwrap();
                        s.lock().unwrap().after_editor.push(now);
                    }
                    "enter" => {
                        let now = std::fs::read_to_string(&p).unwrap();
                        s.lock()
                            .unwrap()
                            .submitted
                            .push(format!("submitted: {now}"));
                        std::fs::write(&p, "").unwrap();
                    }
                    other => panic!("unexpected key {other}"),
                }
            }
        });

        let w = World {
            server,
            prompt,
            seen,
            gedit,
            empty,
            task,
        };
        // Make the agent "editor seen": no pending job -> fallback, file untouched.
        std::fs::write(&w.prompt, "untouched").unwrap();
        let (g, e, st, p) = (
            w.gedit.clone(),
            w.empty.clone(),
            w.server.dir.clone(),
            w.prompt.clone(),
        );
        let ok = tokio::task::spawn_blocking(move || run_editor(&g, &st, &e, &p))
            .await
            .unwrap();
        assert!(ok);
        assert_eq!(w.box_text(), "untouched");
        std::fs::write(&w.prompt, "").unwrap();
        let mut ui = w.server.client("ui", "probe").await;
        let ops = ui.ok("agent.ops", json!({"agent": AGENT})).await;
        let o = &ops["ops"];
        assert_eq!(
            (&o["read"], &o["fill"], &o["submit"]),
            (&json!("editor"), &json!("editor"), &json!("editor")),
            "{ops}"
        );
        assert!(o["steer"].is_null(), "{ops}");
        w
    }

    fn box_text(&self) -> String {
        std::fs::read_to_string(&self.prompt).unwrap()
    }

    async fn ui(&self) -> Client {
        let mut u = self.server.client("ui", "ui").await;
        u.timeout = Duration::from_secs(15);
        u.ok("subscribe", json!({"agent": AGENT})).await;
        u
    }

    async fn draft(&self, ui: &mut Client) -> Value {
        ui.ok("draft.get", json!({"agent": AGENT})).await
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn fill_writes_the_prompt_box() {
    let w = World::start().await;
    let mut ui = w.ui().await;
    let before = w.draft(&mut ui).await;
    let r = ui
        .ok("agent.fill", json!({"agent": AGENT, "text": "hello"}))
        .await;
    assert_eq!(r, json!({}));
    assert_eq!(w.box_text(), "hello");
    ui.next_event("delivered").await;
    assert_eq!(w.draft(&mut ui).await, before);
}

#[tokio::test]
async fn read_captures_the_prompt_box() {
    let w = World::start().await;
    let mut ui = w.ui().await;
    std::fs::write(&w.prompt, "box text").unwrap();
    let before = w.draft(&mut ui).await;
    let r = ui.ok("agent.read", json!({"agent": AGENT})).await;
    assert_eq!(r["text"], "box text");
    assert!(r["rev"].as_u64().unwrap() > before["rev"].as_u64().unwrap());
    assert_eq!(w.draft(&mut ui).await["text"], "box text");
    assert_eq!(w.box_text(), "box text");
}

#[tokio::test]
async fn submit_writes_then_presses_enter() {
    let w = World::start().await;
    let mut ui = w.ui().await;
    let d = w.draft(&mut ui).await;
    ui.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "ship it", "base": d["rev"]}),
    )
    .await;
    let put_rev = w.draft(&mut ui).await["rev"].as_u64().unwrap();
    let r = ui.ok("agent.submit", json!({"agent": AGENT})).await;
    assert_eq!(r["text"], "");
    assert!(r["rev"].as_u64().unwrap() > put_rev);
    assert_eq!(
        w.seen.lock().unwrap().submitted,
        vec!["submitted: ship it".to_owned()]
    );
    assert_eq!(w.draft(&mut ui).await["text"], "");
}

#[tokio::test]
async fn two_fills_in_a_row_are_delivered_in_order() {
    let w = World::start().await;
    let mut ui = w.ui().await;
    let a = ui
        .send_req("agent.fill", json!({"agent": AGENT, "text": "first"}))
        .await;
    // Back to back: the server enqueues in arrival order.
    let b = ui
        .send_req("agent.fill", json!({"agent": AGENT, "text": "second"}))
        .await;
    assert_eq!(result(&ui.res(a).await), &json!({}));
    assert_eq!(result(&ui.res(b).await), &json!({}));
    assert_eq!(w.box_text(), "second");
    // The driver records each run just after it ends; wait for the last.
    for _ in 0..100 {
        if w.seen.lock().unwrap().after_editor.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        w.seen.lock().unwrap().after_editor,
        vec!["first".to_owned(), "second".to_owned()]
    );
}

#[tokio::test]
async fn fill_over_a_different_box_keeps_it_in_history() {
    let w = World::start().await;
    let mut ui = w.ui().await;
    std::fs::write(&w.prompt, "draft A").unwrap();
    ui.ok("agent.fill", json!({"agent": AGENT, "text": "draft B"}))
        .await;
    assert_eq!(w.box_text(), "draft B");
    let h = ui.ok("history.list", json!({"agent": AGENT})).await;
    let found = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["text"] == "draft A" && e["reason"] == "fill");
    assert!(found, "{h}");
}
