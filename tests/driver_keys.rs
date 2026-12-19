//! `agent.keys` (SPEC.md 8.5, 10.4): validation, the agent's lane, routing to
//! client and built-in drivers, failures and the log.

mod common;
use common::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const AGENT: &str = "nvim:1";

/// A server with a short round trip, so a deliver expires quickly.
fn fast() -> Server {
    Server::start_with(&[
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "700"),
        ("AGENTS_BRIDGE_TEST_REPLY_TIMEOUT_MS", "600"),
    ])
}

async fn driver(s: &Server, agents: &[&str]) -> Client {
    let mut d = s.client("driver", "drv").await;
    d.ok("driver.register", json!({"agents": agents})).await;
    d
}

/// Reply with an error that carries `data`.
async fn reply_err_data(c: &mut Client, req: &Value, code: &str, data: Value) {
    c.send(json!({"t":"res","id":req["id"],"ok":false,
        "error":{"code":code,"message":code,"data":data}}))
        .await;
}

fn log(s: &Server) -> String {
    std::fs::read_to_string(s.dir.join("bridge.log")).unwrap_or_default()
}

#[tokio::test]
async fn presses_the_sequence_through_a_client_driver() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "3"}, {"text": "split step 3"}, {"key": "enter"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    assert_eq!(
        req["args"],
        json!({"agent": AGENT, "gap_ms": 50,
               "keys": [{"key": "3"}, {"text": "split step 3"}, {"key": "enter"}]})
    );
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
    // The gap is passed on as given.
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "up"}], "gap_ms": 250}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    assert_eq!(req["args"]["gap_ms"], 250);
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn backtab_reaches_the_driver_and_a_minor_1_client_is_served() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    // A client that says 1.1 (before `backtab`) is served, and may press it.
    let mut c = s.connect().await;
    let r = c
        .ok(
            "hello",
            json!({"version":{"major":1,"minor":1},"role":"ui","token":s.token()}),
        )
        .await;
    assert_eq!(r["version"], json!({"major":1,"minor":2}));
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "backtab"}, {"key": "tab"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    assert_eq!(
        req["args"]["keys"],
        json!([{"key": "backtab"}, {"key": "tab"}])
    );
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn refusals_press_nothing() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let long = "x".repeat(1001);
    let many = vec![json!({"key": "1"}); 65];
    let bad: Vec<Value> = vec![
        json!({"agent": AGENT}),
        json!({"agent": AGENT, "keys": []}),
        json!({"agent": AGENT, "keys": many}),
        json!({"agent": AGENT, "keys": [{}]}),
        json!({"agent": AGENT, "keys": [{"key": "1", "text": "a"}]}),
        json!({"agent": AGENT, "keys": [{"key": "ctrl+c"}]}),
        json!({"agent": AGENT, "keys": [{"key": "shift+tab"}]}),
        json!({"agent": AGENT, "keys": [{"text": ""}]}),
        json!({"agent": AGENT, "keys": [{"text": long}]}),
        json!({"agent": AGENT, "keys": [{"text": "a\nb"}]}),
        json!({"agent": AGENT, "keys": [{"key": "1"}], "gap_ms": 1001}),
        json!({"agent": AGENT, "keys": [{"key": "1"}], "gap_ms": -1}),
        json!({"keys": [{"key": "1"}]}),
        json!({"agent": "Bad Key", "keys": [{"key": "1"}]}),
    ];
    for args in bad {
        let r = c.req("agent.keys", args.clone()).await;
        assert_eq!(err_code(&r), "bad_request", "{args}");
    }
    // The driver never heard of any of them.
    d.expect_silence(Duration::from_millis(300)).await;
    // Neither a press nor a sequence line: the log has only the refusals.
    let l = log(&s);
    assert!(!l.contains(" agent.keys "), "nothing was pressed:\n{l}");
}

#[tokio::test]
async fn no_driver_for_a_key_nobody_drives() {
    let s = fast();
    let mut c = s.client("ui", "caller").await;
    let r = c
        .req(
            "agent.keys",
            json!({"agent": "herdr:p5", "keys": [{"key": "1"}]}),
        )
        .await;
    assert_eq!(err_code(&r), "no_driver");
    // No "editor seen" condition: a driver alone is enough.
    let mut d = driver(&s, &["herdr:p5"]).await;
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": "herdr:p5", "keys": [{"key": "1"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn two_sequences_are_pressed_one_after_the_other() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut a = s.client("ui", "a").await;
    let mut b = s.client("ui", "b").await;
    let ia = a
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}, {"key": "2"}]}),
        )
        .await;
    let ib = b
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "3"}]}),
        )
        .await;
    let first = d.next_request("driver.keys").await;
    // The second one is held back while the first is being pressed.
    d.expect_silence(Duration::from_millis(300)).await;
    d.reply(&first, json!({})).await;
    let second = d.next_request("driver.keys").await;
    let keys: Vec<&Value> = [&first, &second]
        .into_iter()
        .map(|r| &r["args"]["keys"])
        .collect();
    assert_ne!(keys[0], keys[1]);
    d.reply(&second, json!({})).await;
    assert_eq!(result(&a.res(ia).await), &json!({}));
    assert_eq!(result(&b.res(ib).await), &json!({}));
}

#[tokio::test]
async fn a_sequence_waits_for_a_pending_deliver() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    // Make the agent "editor seen", so `agent.fill` has the editor path.
    let f = s.tmp.path().join("box");
    std::fs::write(&f, "").unwrap();
    let mut ec = s.client("editor-call", "ec").await;
    let r = ec
        .req(
            "editor.call",
            json!({"agent": AGENT, "file": f.to_str().unwrap()}),
        )
        .await;
    assert_eq!(result(&r), &json!({"fallback": true}));

    let mut c = s.client("ui", "caller").await;
    let fill = c
        .send_req("agent.fill", json!({"agent": AGENT, "text": "hello"}))
        .await;
    let press = d.next_request("driver.press").await;
    assert_eq!(press["args"]["key"], "editor");
    let pressed_at = Instant::now();
    d.reply(&press, json!({})).await;
    // The deliver is waiting for its editor call; the sequence queues behind.
    let keys = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}]}),
        )
        .await;
    d.expect_silence(Duration::from_millis(300)).await;
    // The round trip expires (700 ms), then the sequence starts.
    let req = d.next_request("driver.keys").await;
    assert!(
        pressed_at.elapsed() >= Duration::from_millis(600),
        "started after {:?}",
        pressed_at.elapsed()
    );
    d.reply(&req, json!({})).await;
    assert_eq!(err_code(&c.res(fill).await), "expired");
    assert_eq!(result(&c.res(keys).await), &json!({}));
}

#[tokio::test]
async fn an_editor_call_during_a_sequence_is_not_a_round_trip() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    let f = s.tmp.path().join("box");
    std::fs::write(&f, "").unwrap();
    let mut ec = s.client("editor-call", "ec").await;
    let r = ec
        .req(
            "editor.call",
            json!({"agent": AGENT, "file": f.to_str().unwrap()}),
        )
        .await;
    assert_eq!(result(&r), &json!({"fallback": true}));
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn a_driver_that_only_knows_press_makes_it_unsupported() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    for code in ["bad_request", "unsupported"] {
        let id = c
            .send_req(
                "agent.keys",
                json!({"agent": AGENT, "keys": [{"key": "1"}]}),
            )
            .await;
        let req = d.next_request("driver.keys").await;
        d.reply_err(&req, code).await;
        assert_eq!(err_code(&c.res(id).await), "unsupported", "{code}");
    }
}

#[tokio::test]
async fn other_driver_errors_keep_their_code() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    d.reply_err(&req, "not_applied").await;
    assert_eq!(err_code(&c.res(id).await), "not_applied");
}

#[tokio::test]
async fn a_driver_that_never_answers_times_out_as_unavailable() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let started = Instant::now();
    // Timeout: 600 ms reply timeout + 2 items x 100 ms.
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}, {"key": "2"}], "gap_ms": 100}),
        )
        .await;
    let _req = d.next_request("driver.keys").await;
    let r = c.res(id).await;
    assert_eq!(err_code(&r), "unavailable");
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(750), "{took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    // The lane was released: the next sequence is pressed.
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
}

#[tokio::test]
async fn a_failed_item_reports_how_many_were_pressed() {
    let s = fast();
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "1"}, {"key": "2"}, {"key": "3"}, {"key": "4"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    reply_err_data(&mut d, &req, "unavailable", json!({"pressed": 2})).await;
    let r = c.res(id).await;
    assert_eq!(err_code(&r), "unavailable");
    assert_eq!(r["error"]["data"], json!({"pressed": 2}));
}

#[tokio::test]
async fn the_log_has_the_sequence_but_not_its_content() {
    let s = Server::start_with(&[("AGENTS_BRIDGE_LOG", "debug")]);
    let mut d = driver(&s, &[AGENT]).await;
    let mut c = s.client("ui", "caller").await;
    let id = c
        .send_req(
            "agent.keys",
            json!({"agent": AGENT, "keys": [{"key": "3"}, {"text": "my secret"}, {"key": "enter"}]}),
        )
        .await;
    let req = d.next_request("driver.keys").await;
    d.reply(&req, json!({})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
    let log = log(&s);
    let line = log
        .lines()
        .find(|l| l.contains(" agent.keys "))
        .unwrap_or_else(|| panic!("no agent.keys line in\n{log}"));
    assert!(line.contains(" INFO "), "{line}");
    for want in [
        "agent=nvim:1",
        "route=client",
        "items=3",
        "outcome=ok",
        "ms=",
    ] {
        assert!(line.contains(want), "{want} missing: {line}");
    }
    assert!(!log.contains("my secret"), "text leaked:\n{log}");
    assert!(!log.contains("secret"), "text leaked:\n{log}");
}

/// The built-in driver, with stub `herdr-app` and `hc` CLIs on PATH.
#[cfg(unix)]
mod builtin {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// A stub that appends its arguments to `log` and fails (exit 1) on its
    /// `fail_at`-th call (1-based), if given.
    fn stub(dir: &Path, name: &str, log: &Path, fail_at: Option<u32>) {
        let fail = fail_at.map_or(String::new(), |n| {
            format!(
                "[ \"$(wc -l < {l})\" -eq {n} ] && exit 1\n",
                l = log.display()
            )
        });
        let p = dir.join(name);
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nPATH=/usr/bin:/bin\necho \"$@\" >> {}\n{fail}exit 0\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn lines(p: &Path) -> Vec<String> {
        std::fs::read_to_string(p)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn with_path(dir: &Path) -> Server {
        let path = dir.to_str().unwrap().to_owned();
        Server::start_with(&[("PATH", path.as_str())])
    }

    #[tokio::test]
    async fn an_app_agent_is_pressed_with_herdr_app() {
        let d = tempfile::tempdir().unwrap();
        let rec = d.path().join("rec");
        stub(d.path(), "herdr-app", &rec, None);
        let s = with_path(d.path());
        let mut c = s.client("ui", "caller").await;
        let r = c
            .req(
                "agent.keys",
                json!({"agent": "app:t3", "gap_ms": 0,
                       "keys": [{"key": "3"}, {"text": "split step 3"}, {"key": "enter"}]}),
            )
            .await;
        assert_eq!(result(&r), &json!({}));
        assert_eq!(
            lines(&rec),
            vec![
                r#"do terminal.send_key {"keys":"3","terminal":"t3"}"#,
                r#"do terminal.send_text {"terminal":"t3","text":"split step 3"}"#,
                r#"do terminal.send_key {"keys":"enter","terminal":"t3"}"#,
            ]
        );
        let l = log(&s);
        let line = l.lines().find(|l| l.contains(" agent.keys ")).expect("log");
        assert!(
            line.contains("route=herdr-app") && line.contains("items=3"),
            "{line}"
        );
        assert!(!l.contains("split step"), "text leaked");
    }

    #[tokio::test]
    async fn a_failing_third_item_of_four_stops_the_sequence() {
        let d = tempfile::tempdir().unwrap();
        let rec = d.path().join("rec");
        stub(d.path(), "herdr-app", &rec, Some(3));
        let s = with_path(d.path());
        let mut c = s.client("ui", "caller").await;
        let r = c
            .req(
                "agent.keys",
                json!({"agent": "app:t3", "gap_ms": 0,
                       "keys": [{"key": "1"}, {"key": "2"}, {"key": "3"}, {"key": "4"}]}),
            )
            .await;
        assert_eq!(err_code(&r), "unavailable");
        assert_eq!(r["error"]["data"], json!({"pressed": 2}));
        // The third item was tried (and failed); the fourth never was.
        assert_eq!(lines(&rec).len(), 3, "{:?}", lines(&rec));
    }

    #[tokio::test]
    async fn without_herdr_app_hc_presses_each_item() {
        let d = tempfile::tempdir().unwrap();
        let rec = d.path().join("rec");
        stub(d.path(), "hc", &rec, None);
        let s = with_path(d.path());
        let mut c = s.client("ui", "caller").await;
        let r = c
            .req(
                "agent.keys",
                json!({"agent": "app:t3", "gap_ms": 0,
                       "keys": [{"key": "escape"}, {"text": "a b"}]}),
            )
            .await;
        assert_eq!(result(&r), &json!({}));
        assert_eq!(lines(&rec), vec!["keys t3 esc", "keys t3 a space b"]);
        let r = c
            .req(
                "agent.keys",
                json!({"agent": "app:t3", "keys": [{"text": "héllo"}]}),
            )
            .await;
        assert_eq!(err_code(&r), "unsupported");
        assert_eq!(r["error"]["data"], json!({"pressed": 0}));
    }
}
