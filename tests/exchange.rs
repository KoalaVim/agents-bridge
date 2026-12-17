//! The editor round trip: lanes, `editor.call` answers and the editor path
//! of agent.read/fill/submit.

mod common;
use common::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

const AGENT: &str = "nvim:1";

/// Knobs a test sets on the fake driver.
#[derive(Default)]
struct Cfg {
    delay: Duration,
    fail_editor: Option<&'static str>,
    fail_enter: Option<&'static str>,
}

/// A client driver answering `driver.press` in a background task. Aborting
/// the handle drops the client, which closes its connection.
struct Driver {
    log: Arc<Mutex<Vec<(String, Instant)>>>,
    cfg: Arc<Mutex<Cfg>>,
    task: JoinHandle<()>,
}

impl Driver {
    async fn start(s: &Server, agents: &[&str]) -> Driver {
        let mut c = s.client("driver", "drv").await;
        c.ok("driver.register", json!({"agents": agents})).await;
        c.timeout = Duration::from_secs(120);
        let log: Arc<Mutex<Vec<(String, Instant)>>> = Arc::default();
        let cfg: Arc<Mutex<Cfg>> = Arc::default();
        let (l, g) = (log.clone(), cfg.clone());
        let task = tokio::spawn(async move {
            loop {
                let Some(req) = c
                    .next_where(|m| m["t"] == "req" && m["op"] == "driver.press")
                    .await
                else {
                    return;
                };
                let key = req["args"]["key"].as_str().unwrap().to_owned();
                assert_eq!(req["args"]["agent"], AGENT);
                l.lock().unwrap().push((key.clone(), Instant::now()));
                let (delay, fail) = {
                    let g = g.lock().unwrap();
                    let fail = if key == "editor" {
                        g.fail_editor
                    } else {
                        g.fail_enter
                    };
                    (g.delay, fail)
                };
                tokio::time::sleep(delay).await;
                match fail {
                    Some(code) => c.reply_err(&req, code).await,
                    None => c.reply(&req, json!({})).await,
                }
            }
        });
        Driver { log, cfg, task }
    }

    fn presses(&self, key: &str) -> Vec<Instant> {
        let log = self.log.lock().unwrap();
        log.iter()
            .filter(|(k, _)| k == key)
            .map(|(_, t)| *t)
            .collect()
    }
}

fn fast(extra: &[(&'static str, &'static str)]) -> Server {
    let mut env = vec![
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "500"),
        ("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS", "3000"),
    ];
    env.extend_from_slice(extra);
    Server::start_with(&env)
}

fn prompt_file(s: &Server, name: &str, text: &str) -> String {
    let p = s.tmp.path().join(name);
    std::fs::write(&p, text).unwrap();
    p.to_str().unwrap().to_owned()
}

/// An `editor-call` client that has sent `editor.call`; drop it to "exit".
async fn editor_call(s: &Server, agent: &str, file: &str) -> (Client, Value) {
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

async fn ui(s: &Server, agent: &str) -> Client {
    let mut u = s.client("ui", "ui").await;
    u.ok("subscribe", json!({"agent": agent})).await;
    u
}

/// A ready, editor-seen nvim:1 with a driver and a ui subscriber.
async fn setup(extra: &[(&'static str, &'static str)]) -> (Server, Driver, Client) {
    let s = fast(extra);
    let d = Driver::start(&s, &[AGENT]).await;
    see(&s, AGENT).await;
    let u = ui(&s, AGENT).await;
    (s, d, u)
}

fn ops_all_null(ev: &Value) -> bool {
    let o = &ev["data"]["ops"];
    o["read"].is_null() && o["fill"].is_null() && o["submit"].is_null()
}

#[tokio::test]
async fn first_call_changes_ops() {
    let s = fast(&[]);
    let _d = Driver::start(&s, &[AGENT]).await;
    let mut u = ui(&s, AGENT).await;
    let f = prompt_file(&s, "p", "");
    let (_c, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"fallback": true}));
    let ev = u
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["ops"]["fill"] == "editor")
        .await
        .expect("draft.changed with editor ops");
    let o = &ev["data"]["ops"];
    assert_eq!(o["read"], "editor");
    assert_eq!(o["submit"], "editor");
    assert!(o["steer"].is_null());
}

#[tokio::test]
async fn fill_normal_delivery_and_history() {
    let (s, d, mut u) = setup(&[]).await;
    let mut caller = s.client("ui", "caller").await;
    let id = caller
        .send_req("agent.fill", json!({"agent": AGENT, "text": "draft B"}))
        .await;
    // The press goes out on enqueue.
    let end = Instant::now() + WAIT;
    while d.presses("editor").is_empty() {
        assert!(Instant::now() < end, "no editor press");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let file = prompt_file(&s, "box", "draft A");
    let (ec, r) = editor_call(&s, AGENT, &file).await;
    assert_eq!(result(&r), &json!({"write": "draft B"}));
    // Not delivered while the editor command is still connected.
    u.expect_no_event("delivered", Duration::from_millis(300))
        .await;
    let dropped = Instant::now();
    drop(ec);
    u.next_event("delivered").await;
    assert!(dropped.elapsed() < Duration::from_millis(2500)); // guard is 3000
    assert_eq!(result(&caller.res(id).await), &json!({}));
    // History holds the old box text; the draft is untouched.
    let h = caller.ok("history.list", json!({"agent": AGENT})).await;
    let e = &h["entries"][0];
    assert_eq!(
        (e["text"].as_str(), e["reason"].as_str()),
        (Some("draft A"), Some("fill"))
    );
    let dr = caller.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!(dr["text"], "");
}

#[tokio::test]
async fn two_deliveries_in_a_row() {
    let (s, d, _u) = setup(&[]).await;
    let mut c = s.client("ui", "c").await;
    let a = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "one"}))
        .await;
    // Back to back: the server enqueues in arrival order.
    let b = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "two"}))
        .await;
    let f = prompt_file(&s, "box", "");
    // Like an agent: the editor runs after the press.
    let end = Instant::now() + WAIT;
    while d.presses("editor").is_empty() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"write": "one"}));
    drop(ec);
    assert_eq!(result(&c.res(a).await), &json!({}));
    let (ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"write": "two"}));
    drop(ec);
    assert_eq!(result(&c.res(b).await), &json!({}));
    // The press runs in its own task and may land after the answer.
    let end = Instant::now() + WAIT;
    while d.presses("editor").len() < 2 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(d.presses("editor").len(), 2);
}

#[tokio::test]
async fn slow_driver_does_not_use_up_the_round_trip() {
    let (s, d, _u) = setup(&[]).await;
    let delay = Duration::from_millis(1200);
    d.cfg.lock().unwrap().delay = delay;
    let f = prompt_file(&s, "box", "");
    let mut c = s.client("ui", "c").await;
    let id = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "x"}))
        .await;
    // The press is answered `delay` after it arrives: well past the 500 ms
    // round trip, had the timer started with the press. Call 100 ms after
    // the answer, timed from the press itself so a slow runner's setup
    // (Windows CI) doesn't eat the remaining ~400 ms of the round trip.
    let end = Instant::now() + Duration::from_secs(10);
    while d.presses("editor").is_empty() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let pressed = d.presses("editor")[0];
    tokio::time::sleep_until((pressed + delay + Duration::from_millis(100)).into()).await;
    let (ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"write": "x"}));
    drop(ec);
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn failed_press_expires_after_round_trip() {
    let (s, d, _u) = setup(&[]).await;
    d.cfg.lock().unwrap().fail_editor = Some("unavailable");
    let mut c = s.client("ui", "c").await;
    let t = Instant::now();
    let r = c
        .req("agent.fill", json!({"agent": AGENT, "text": "x"}))
        .await;
    assert_eq!(err_code(&r), "expired");
    assert!(
        t.elapsed() >= Duration::from_millis(450),
        "{:?}",
        t.elapsed()
    );
}

#[tokio::test]
async fn expired_delivery_goes_to_history() {
    let (s, _d, mut u) = setup(&[]).await;
    let mut c = s.client("ui", "c").await;
    let t = Instant::now();
    let r = c
        .req("agent.fill", json!({"agent": AGENT, "text": "lost"}))
        .await;
    assert_eq!(err_code(&r), "expired");
    assert!(t.elapsed() >= Duration::from_millis(450));
    let ev = u.next_event("expired").await;
    assert_eq!(ev["data"], json!({"text": "lost"}));
    let h = c.ok("history.list", json!({"agent": AGENT})).await;
    assert_eq!(h["entries"][0]["text"], "lost");
    assert_eq!(h["entries"][0]["reason"], "expired");
    // The lane is free again: a later fill is pressed again.
    let r = c
        .req("agent.fill", json!({"agent": AGENT, "text": "again"}))
        .await;
    assert_eq!(err_code(&r), "expired");
}

#[tokio::test]
async fn concurrent_calls_one_write() {
    let (s, _d, _u) = setup(&[]).await;
    let mut c = s.client("ui", "c").await;
    let id = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "w"}))
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let f = prompt_file(&s, "box", "");
    let mut e1 = s.client("editor-call", "e1").await;
    let mut e2 = s.client("editor-call", "e2").await;
    let args = json!({"agent": AGENT, "file": f});
    let i1 = e1.send_req("editor.call", args.clone()).await;
    let i2 = e2.send_req("editor.call", args).await;
    let r1 = e1.res(i1).await;
    let r2 = e2.res(i2).await;
    let writes = [&r1, &r2]
        .iter()
        .filter(|r| r["result"].get("write").is_some())
        .count();
    assert_eq!(writes, 1, "{r1} {r2}");
    drop((e1, e2));
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn guard_confirms_when_editor_never_closes() {
    let (s, _d, mut u) = setup(&[("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS", "400")]).await;
    let mut c = s.client("ui", "c").await;
    let id = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "w"}))
        .await;
    let f = prompt_file(&s, "box", "");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert!(r["result"].get("write").is_some());
    let t = Instant::now();
    u.next_event("delivered").await;
    assert!(t.elapsed() < Duration::from_millis(3000));
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn read_the_box() {
    let (s, _d, mut u) = setup(&[]).await;
    let mut c = s.client("ui", "reader").await;
    let id = c.send_req("agent.read", json!({"agent": AGENT})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let f = prompt_file(&s, "box", "hi");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"read": true}));
    let r = c.res(id).await;
    assert_eq!(result(&r)["text"], "hi");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "hi");
    let ev = u
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["text"] == "hi")
        .await
        .unwrap();
    assert_eq!(ev["data"]["by"], "reader");
}

#[tokio::test]
async fn read_failure_falls_back_and_fails_unavailable() {
    let (s, _d, _u) = setup(&[]).await;
    let mut c = s.client("ui", "reader").await;
    let id = c.send_req("agent.read", json!({"agent": AGENT})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let missing = s.tmp.path().join("nope");
    let (_ec, r) = editor_call(&s, AGENT, missing.to_str().unwrap()).await;
    assert_eq!(result(&r), &json!({"fallback": true}));
    assert_eq!(err_code(&c.res(id).await), "unavailable");
}

#[tokio::test]
async fn claimed_with_driver_opens_only_the_claimant() {
    let s = fast(&[]);
    let _d = Driver::start(&s, &[AGENT]).await;
    let mut nv = s.client("editor", "nv").await;
    nv.ok("subscribe", json!({"agent": AGENT})).await;
    nv.ok("editor.claim", json!({"agent": AGENT})).await;
    let mut other = s.client("editor", "other").await;
    other.ok("subscribe", json!({"agent": AGENT})).await;
    let f = prompt_file(&s, "box", "typed so far");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    let ev = nv.next_event("editor.open").await;
    assert_eq!(ev["data"]["text"], "typed so far");
    assert_eq!(ev["data"]["rev"], 1);
    other
        .expect_no_event("editor.open", Duration::from_millis(300))
        .await;
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "typed so far");
    let d = nv.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!(d["text"], "typed so far");
}

#[tokio::test]
async fn unclaimed_editor_subscribers_all_get_open() {
    let s = fast(&[]);
    let _d = Driver::start(&s, &[AGENT]).await;
    let mut a = s.client("editor", "a").await;
    a.ok("subscribe", json!({"agent": AGENT})).await;
    let mut b = s.client("editor", "b").await;
    b.ok("subscribe", json!({"agent": AGENT})).await;
    let mut ui = ui(&s, AGENT).await;
    let f = prompt_file(&s, "box", "t");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    a.next_event("editor.open").await;
    b.next_event("editor.open").await;
    ui.expect_no_event("editor.open", Duration::from_millis(200))
        .await;
}

#[tokio::test]
async fn claimed_but_no_fill_path_falls_back() {
    let s = fast(&[]);
    let mut nv = s.client("editor", "nv").await;
    nv.ok("subscribe", json!({"agent": AGENT})).await;
    nv.ok("editor.claim", json!({"agent": AGENT})).await;
    let f = prompt_file(&s, "box", "t");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"fallback": true}));
    nv.expect_no_event("editor.open", Duration::from_millis(200))
        .await;
}

#[tokio::test]
async fn nobody_listening_falls_back() {
    let s = fast(&[]);
    let _d = Driver::start(&s, &[AGENT]).await;
    let f = prompt_file(&s, "box", "t");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"fallback": true}));
}

#[tokio::test]
async fn editor_call_validates_args() {
    let s = fast(&[]);
    let mut c = s.client("editor-call", "ec").await;
    let r = c.req("editor.call", json!({"agent": AGENT})).await;
    assert_eq!(err_code(&r), "bad_request");
    let r = c.req("editor.call", json!({"file": "/x"})).await;
    assert_eq!(err_code(&r), "bad_request");
}

#[tokio::test]
async fn no_driver_for_editor_seen_herdr_agent() {
    let s = fast(&[]);
    see(&s, "herdr:p1").await;
    let mut c = s.client("ui", "c").await;
    for op in ["agent.fill", "agent.read", "agent.submit"] {
        let r = c.req(op, json!({"agent": "herdr:p1", "text": "x"})).await;
        assert_eq!(err_code(&r), "no_driver", "{op}");
    }
}

#[tokio::test]
async fn steer_is_unsupported_on_the_editor_path() {
    let (s, _d, _u) = setup(&[]).await;
    let mut c = s.client("ui", "c").await;
    let r = c
        .req("agent.steer", json!({"agent": AGENT, "text": "x"}))
        .await;
    assert_eq!(err_code(&r), "unsupported");
}

#[tokio::test]
async fn submit_presses_enter_after_the_editor_command_closed() {
    let (s, d, _u) = setup(&[]).await;
    let mut c = s.client("ui", "c").await;
    c.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "go", "base": 0}),
    )
    .await;
    let id = c.send_req("agent.submit", json!({"agent": AGENT})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let f = prompt_file(&s, "box", "");
    let (ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"write": "go"}));
    let dropped = Instant::now();
    drop(ec);
    let r = c.res(id).await;
    assert_eq!(result(&r), &json!({"text": "", "rev": 2}));
    let enters = d.presses("enter");
    assert_eq!(enters.len(), 1);
    assert!(
        enters[0].duration_since(dropped) >= Duration::from_millis(150),
        "{:?}",
        enters[0].duration_since(dropped)
    );
    let g = c.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!((g["text"].as_str(), g["rev"].as_u64()), (Some(""), Some(2)));
}

#[tokio::test]
async fn enter_failure_fails_submit_and_keeps_draft() {
    let (s, d, _u) = setup(&[]).await;
    d.cfg.lock().unwrap().fail_enter = Some("unavailable");
    let mut c = s.client("ui", "c").await;
    c.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "go", "base": 0}),
    )
    .await;
    let id = c.send_req("agent.submit", json!({"agent": AGENT})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let f = prompt_file(&s, "box", "");
    let (ec, r) = editor_call(&s, AGENT, &f).await;
    assert!(r["result"].get("write").is_some());
    drop(ec);
    assert_eq!(err_code(&c.res(id).await), "unavailable");
    let g = c.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!(
        (g["text"].as_str(), g["rev"].as_u64()),
        (Some("go"), Some(1))
    );
}

#[tokio::test]
async fn submit_rejects_blank_text() {
    let (s, _d, _u) = setup(&[]).await;
    let mut c = s.client("ui", "c").await;
    let r = c.req("agent.submit", json!({"agent": AGENT})).await;
    assert_eq!(err_code(&r), "bad_request");
}

#[tokio::test]
async fn neovim_quits_clears_editor_ops() {
    let (_s, d, mut u) = setup(&[]).await;
    d.task.abort();
    let ev = u
        .next_where(|m| m["ev"] == "draft.changed" && ops_all_null(m))
        .await
        .expect("draft.changed with null ops");
    assert!(ev["data"]["ops"]["steer"].is_null());
}

#[cfg(unix)]
#[tokio::test]
async fn builtin_herdr_app_driver_end_to_end() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = tmp.path().join("calls.log");
    let stub = bin.join("herdr-app");
    std::fs::write(
        &stub,
        format!("#!/bin/sh\necho \"$@\" >> {}\n", log.display()),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = bin.to_str().unwrap().to_owned();
    let s = Server::start_with(&[("PATH", &path), ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "500")]);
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
    assert!(
        calls.contains("terminal.send_key") && calls.contains("ctrl-g"),
        "{calls}"
    );
}

/// A claimed editor client `nv` for AGENT (with a driver, so fill has a path).
async fn claimed(s: &Server) -> Client {
    let mut nv = s.client("editor", "nv").await;
    nv.ok("subscribe", json!({"agent": AGENT})).await;
    nv.ok("editor.claim", json!({"agent": AGENT})).await;
    nv
}

#[tokio::test]
async fn draft_newer_than_the_box_wins_on_a_person_pressed_editor_key() {
    let s = fast(&[]);
    let _d = Driver::start(&s, &[AGENT]).await;
    let mut nv = claimed(&s).await;
    // The box was synced once (its text became the draft, rev 1) ...
    let f = prompt_file(&s, "box", "box text");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    assert_eq!(nv.next_event("editor.open").await["data"]["rev"], 1);
    // ... then a person edits the draft on the page.
    let mut page = s.client("ui", "page").await;
    page.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "page edit", "base": 1}),
    )
    .await;
    // The box still holds the older text; the person presses the editor key.
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    let ev = nv.next_event("editor.open").await;
    assert_eq!(ev["data"]["text"], "page edit");
    assert_eq!(ev["data"]["rev"], 2);
    let d = page.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!(
        (d["text"].as_str(), d["rev"].as_u64()),
        (Some("page edit"), Some(2))
    );
    let h = page.ok("history.list", json!({"agent": AGENT})).await;
    assert_eq!(h["entries"][0]["text"], "box text");
    assert_eq!(h["entries"][0]["reason"], "replaced");
    // The file is left alone; a second press keeps the draft too.
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "box text");
    let (_ec, _) = editor_call(&s, AGENT, &f).await;
    assert_eq!(
        nv.next_event("editor.open").await["data"]["text"],
        "page edit"
    );
}

#[tokio::test]
async fn synced_box_wins_over_an_unchanged_draft() {
    let (s, _d, _u) = setup(&[]).await;
    let mut nv = claimed(&s).await;
    let mut page = s.client("ui", "page").await;
    page.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "page edit", "base": 0}),
    )
    .await;
    // A read of the box (editor path) syncs it: box text becomes the draft.
    let f = prompt_file(&s, "box", "box v1");
    let rid = page.send_req("agent.read", json!({"agent": AGENT})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"read": true}));
    let _ = page.res(rid).await;
    let d = page.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!(
        (d["text"].as_str(), d["rev"].as_u64()),
        (Some("box v1"), Some(2))
    );
    // The person types more in the box and presses the key: the box wins.
    std::fs::write(&f, "box v2").unwrap();
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    let ev = nv.next_event("editor.open").await;
    assert_eq!(ev["data"]["text"], "box v2");
    let d = page.ok("draft.get", json!({"agent": AGENT})).await;
    assert_eq!(d["text"], "box v2");
}

#[tokio::test]
async fn equal_box_and_draft_is_a_no_op() {
    let s = fast(&[]);
    let _d = Driver::start(&s, &[AGENT]).await;
    let mut nv = claimed(&s).await;
    let mut page = s.client("ui", "page").await;
    page.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "same", "base": 0}),
    )
    .await;
    let f = prompt_file(&s, "box", "same");
    let (_ec, r) = editor_call(&s, AGENT, &f).await;
    assert_eq!(result(&r), &json!({"opened": true}));
    let ev = nv.next_event("editor.open").await;
    assert_eq!(
        (ev["data"]["text"].as_str(), ev["data"]["rev"].as_u64()),
        (Some("same"), Some(1))
    );
    let h = page.ok("history.list", json!({"agent": AGENT})).await;
    assert!(h["entries"].as_array().unwrap().is_empty());
}
