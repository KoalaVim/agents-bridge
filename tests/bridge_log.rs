//! `bridge.log` (SPEC.md 4.2.1): a real server writes one line per event and
//! never the token or a draft text.

mod common;
use common::*;
use serde_json::json;

fn read_log(s: &Server) -> String {
    std::fs::read_to_string(s.dir.join("bridge.log")).expect("bridge.log")
}

#[tokio::test]
async fn hello_is_logged_without_token_or_text() {
    let s = Server::start_with(&[("AGENTS_BRIDGE_LOG", "debug")]);
    let mut c = s.client("ui", "log-test").await;
    c.ok(
        "draft.put",
        json!({"agent": "nvim:1", "text": "top secret prompt", "base": 0}),
    )
    .await;
    let log = read_log(&s);

    let start = log
        .lines()
        .find(|l| l.contains(" serve.start "))
        .expect("serve.start");
    assert!(start.contains(&format!("pid={}", s.pid())), "{start}");
    assert!(start.contains(&format!("port={}", s.port())), "{start}");
    assert!(start.contains("launcher_pid="), "{start}");

    let hello = log
        .lines()
        .find(|l| l.contains(" hello ") && l.contains("name=log-test"))
        .expect("hello line");
    assert!(hello.contains(" INFO "), "{hello}");
    assert!(
        hello.contains("role=ui") && hello.contains("transport=jsonl"),
        "{hello}"
    );
    // `2026-12-15T10:11:12.345Z INFO ...`
    let ts = hello.split(' ').next().unwrap();
    assert_eq!(ts.len(), 24, "{ts}");
    assert!(ts.ends_with('Z') && ts.as_bytes()[10] == b'T' && ts.as_bytes()[19] == b'.');

    assert!(
        log.contains(" DEBUG req ") && log.contains("op=draft.put"),
        "{log}"
    );
    assert!(
        log.contains(" DEBUG draft.changed ") && log.contains("hash="),
        "{log}"
    );
    assert!(!log.contains("top secret"), "draft text leaked: {log}");
    assert!(!log.contains(s.token()), "token leaked");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(s.dir.join("bridge.log"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let out = s.cli(&["stop"]);
    assert!(out.status.success());
    let log = read_log(&s);
    assert!(log.contains(" serve.stopping ") && log.contains("shutdown op by agents-bridge-stop"));
    assert!(log.contains(" session.close "));
    assert!(log.contains(" serve.stop "));
}

#[tokio::test]
async fn default_level_is_info_and_off_writes_nothing() {
    let s = Server::start_with(&[("AGENTS_BRIDGE_LOG", "info")]);
    let mut c = s.client("ui", "quiet").await;
    c.ok("draft.get", json!({"agent": "nvim:1"})).await;
    let bad = c
        .req(
            "draft.put",
            json!({"agent": "nvim:1", "text": 1, "base": 0}),
        )
        .await;
    assert_eq!(err_code(&bad), "bad_request");
    let log = read_log(&s);
    assert!(!log.contains(" DEBUG "), "{log}");
    assert!(
        log.contains(" req.failed ") && log.contains("code=bad_request"),
        "{log}"
    );

    let off = Server::start_with(&[("AGENTS_BRIDGE_LOG", "off")]);
    off.client("ui", "x").await;
    assert!(!off.dir.join("bridge.log").exists());
}
