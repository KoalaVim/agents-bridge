//! Server lifecycle: single instance, bridge.json, shutdown, idle, CLI.

mod common;
use common::*;
use serde_json::json;
use std::time::Duration;

const SHORT_IDLE: &[(&str, &str)] = &[("AGENTS_BRIDGE_TEST_IDLE_MS", "400")];

#[tokio::test]
async fn second_serve_exits_zero_and_leaves_bridge_json() {
    let s = Server::start();
    let before = std::fs::read(s.dir.join("bridge.json")).unwrap();
    let out = s.cli(&["serve"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(s.dir.join("bridge.json")).unwrap(), before);
    // The first server still answers.
    s.client("ui", "x").await;
}

#[tokio::test]
async fn concurrent_starts_leave_exactly_one_server() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let mut a = spawn_serve(&dir, &[]);
    let mut b = spawn_serve(&dir, &[]);
    let end = std::time::Instant::now() + WAIT;
    let (loser_status, winner_pid) = loop {
        if let Some(s) = a.0.try_wait().unwrap() {
            break (s, b.pid());
        }
        if let Some(s) = b.0.try_wait().unwrap() {
            break (s, a.pid());
        }
        assert!(std::time::Instant::now() < end, "neither serve exited");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(loser_status.success());
    let d = wait_disc(&dir, None, WAIT).expect("bridge.json");
    assert_eq!(d.pid, winner_pid);
    // The winner keeps running.
    let c = Client::connect(d.port).await;
    drop(c);
}

#[tokio::test]
async fn bridge_json_contents_and_modes() {
    let s = Server::start();
    let v = &s.disc.raw;
    assert_eq!(v["pid"], json!(s.pid()));
    assert!(v["port"].as_u64().unwrap() > 0);
    assert_eq!(s.token().len(), 43);
    assert!(s
        .token()
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    assert_eq!(v["protocol"], json!({"major": 1, "minor": 0}));
    assert!(v["version"].is_string());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&s.dir.join("bridge.json")), 0o600);
        assert_eq!(mode(&s.dir), 0o700);
    }
}

#[tokio::test]
async fn restart_changes_token() {
    let mut s = Server::start();
    let (dir, first) = (s.dir.clone(), s.token().to_owned());
    assert_eq!(s.cli(&["stop"]).status.code(), Some(0));
    assert!(s.wait_exit(WAIT).is_some());
    let s2 = Server::start_in(tempfile::tempdir().unwrap(), dir, &[]);
    assert_ne!(s2.token(), first);
}

#[tokio::test]
async fn binds_loopback_only() {
    let s = Server::start();
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", s.port()))
        .await
        .is_ok());
    #[cfg(unix)]
    if let Ok(out) = std::process::Command::new("lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &s.pid().to_string(),
            "-iTCP",
            "-sTCP:LISTEN",
        ])
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        if text.contains("LISTEN") {
            assert!(text.contains("127.0.0.1:"), "not loopback: {text}");
            assert!(!text.contains("*:"), "wildcard bind: {text}");
        }
    }
}

#[tokio::test]
async fn shutdown_op_replies_exits_and_removes_bridge_json() {
    let mut s = Server::start();
    let mut c = s.client("ui", "x").await;
    let r = c.req("shutdown", json!({})).await;
    assert_eq!(result(&r), &json!({}));
    let st = s.wait_exit(WAIT).expect("server exits");
    assert!(st.success());
    assert!(!s.dir.join("bridge.json").exists());
    c.expect_closed().await;
}

#[tokio::test]
async fn idle_exit_with_no_sessions() {
    let mut s = Server::start_with(SHORT_IDLE);
    assert!(s.wait_exit(WAIT).expect("idle exit").success());
    assert!(!s.dir.join("bridge.json").exists());
}

#[tokio::test]
async fn open_session_keeps_server_up_then_idle_exit() {
    let mut s = Server::start_with(SHORT_IDLE);
    let c = s.client("ui", "quiet").await;
    assert!(s.wait_exit(Duration::from_millis(1500)).is_none());
    drop(c);
    assert!(
        s.wait_exit(WAIT).is_some(),
        "exits after the session closes"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn sigterm_closes_sessions_flushes_drafts_removes_bridge_json() {
    let mut s = Server::start();
    let mut c = s.client("ui", "x").await;
    s.signal(libc::SIGTERM);
    c.expect_closed().await;
    assert!(s.wait_exit(WAIT).expect("exit").success());
    assert!(!s.dir.join("bridge.json").exists());
    assert!(s.dir.join("drafts.json").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn detach_returns_and_server_is_up_then_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let t = std::time::Instant::now();
    let out = cli_in(&dir, &["serve", "--detach"], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(t.elapsed() < Duration::from_secs(5));
    let d = read_disc(&dir).expect("bridge.json after detach");
    let mut c = Client::connect(d.port).await;
    c.hello(&d.token, "ui", "x").await;
    drop(c);
    // `stop` shuts it down and bridge.json goes away.
    let out = cli_in(&dir, &["stop"], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!dir.join("bridge.json").exists());
}

#[tokio::test]
async fn status_without_and_with_server() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let out = cli_in(&dir, &["status"], &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("not running"));

    let s = Server::start();
    let out = s.cli(&["status"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains(&s.pid().to_string()), "{text}");
    assert!(text.contains(&s.port().to_string()), "{text}");
    assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
}

#[tokio::test]
async fn stop_removes_bridge_json_and_is_ok_when_not_running() {
    let mut s = Server::start();
    let out = s.cli(&["stop"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!s.dir.join("bridge.json").exists());
    assert!(s.wait_exit(WAIT).is_some());

    let tmp = tempfile::tempdir().unwrap();
    let out = cli_in(&tmp.path().join("none"), &["stop"], &[]);
    assert_eq!(out.status.code(), Some(0));
}
