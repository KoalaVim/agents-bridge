//! JSON-lines transport and the hello handshake.

mod common;
use common::*;
use serde_json::json;
use std::time::Duration;

fn short(ms: &'static str) -> [(&'static str, &'static str); 1] {
    [("AGENTS_BRIDGE_TEST_FIRST_BYTE_MS", ms)]
}

#[tokio::test]
async fn garbage_first_byte_is_closed_without_reply() {
    let s = Server::start();
    let mut c = s.connect().await;
    c.send_raw(b"\x00").await.unwrap();
    assert!(c.expect_closed().await.is_empty());
}

#[tokio::test]
async fn silent_client_is_closed_after_first_byte_timeout() {
    let s = Server::start_with(&short("300"));
    let mut c = s.connect().await;
    let t = std::time::Instant::now();
    c.expect_closed().await;
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn leading_whitespace_then_json_works() {
    let s = Server::start();
    let mut c = s.connect().await;
    let hello = json!({"t":"req","id":1,"op":"hello","args":s.hello_args("ui","ws")});
    c.send_raw(format!("\n \r\n\t {hello}\n").as_bytes())
        .await
        .unwrap();
    let r = c.res(1).await;
    assert_eq!(result(&r)["version"], json!({"major":1,"minor":2}));
}

#[tokio::test]
async fn pipelined_requests_are_both_answered() {
    let s = Server::start();
    let mut c = s.connect().await;
    let h = json!({"t":"req","id":1,"op":"hello","args":s.hello_args("ui","p")});
    let f = json!({"t":"req","id":2,"op":"frobnicate","args":{}});
    c.send_raw(format!("{h}\n\n  \n{f}\n").as_bytes())
        .await
        .unwrap();
    assert!(result(&c.res(1).await)["session"].is_string());
    assert_eq!(err_code(&c.res(2).await), "bad_request");
}

#[tokio::test]
async fn not_json_then_valid_request() {
    let s = Server::start();
    let mut c = s.connect().await;
    c.send_raw(b"{oops\n").await.unwrap();
    let m = c.next_where(|m| m["t"] == "res").await.unwrap();
    assert_eq!(m["id"], json!(null));
    assert_eq!(err_code(&m), "bad_request");
    c.hello(s.token(), "ui", "x").await;
}

#[tokio::test]
async fn oversized_line_closes_connection() {
    let s = Server::start();
    let mut c = s.connect().await;
    let mut big = vec![b'a'; 5 * 1024 * 1024];
    big[0] = b'{';
    let _ = c.send_raw(&big).await; // may fail once the server closes
    c.expect_closed().await;
}

#[tokio::test]
async fn wrong_token_is_unauthorized_then_closed() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c.req("hello", hello_args("not-the-token", "ui", "x")).await;
    assert_eq!(err_code(&r), "unauthorized");
    c.expect_closed().await;
}

#[tokio::test]
async fn missing_token_is_unauthorized() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c
        .req(
            "hello",
            json!({"version":{"major":1,"minor":0},"role":"ui"}),
        )
        .await;
    assert_eq!(err_code(&r), "unauthorized");
    c.expect_closed().await;
}

#[tokio::test]
async fn other_major_is_version_error_then_closed() {
    let s = Server::start();
    let mut c = s.connect().await;
    let mut a = s.hello_args("ui", "x");
    a["version"] = json!({"major":2,"minor":0});
    let r = c.req("hello", a).await;
    assert_eq!(err_code(&r), "version");
    assert_eq!(r["error"]["data"], json!({"speaks":[1]}));
    c.expect_closed().await;
}

#[tokio::test]
async fn missing_version_is_bad_request_and_stays_open() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c.req("hello", json!({"role":"ui","token":s.token()})).await;
    assert_eq!(err_code(&r), "bad_request");
    c.hello(s.token(), "ui", "x").await;
}

#[tokio::test]
async fn unknown_role_is_bad_request_then_second_hello_succeeds() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c.req("hello", s.hello_args("admin", "x")).await;
    assert_eq!(err_code(&r), "bad_request");
    c.hello(s.token(), "editor", "x").await;
}

/// The bridge speaks 1.2 on JSON lines, and in `bridge.json`; any minor of the
/// same major is accepted (SPEC.md 8.3).
#[tokio::test]
async fn hello_reports_1_2_and_accepts_any_minor() {
    let s = Server::start();
    assert_eq!(s.disc.raw["protocol"], json!({"major":1,"minor":2}));
    for minor in [0, 1, 2, 7] {
        let mut c = s.connect().await;
        let r = c
            .ok(
                "hello",
                json!({"version":{"major":1,"minor":minor},"role":"ui","token":s.token()}),
            )
            .await;
        assert_eq!(r["version"], json!({"major":1,"minor":2}), "client {minor}");
    }
}

#[tokio::test]
async fn hello_result_and_default_name() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c
        .ok(
            "hello",
            json!({"version":{"major":1,"minor":0},"role":"driver","token":s.token()}),
        )
        .await;
    // The client said 1.0; the bridge reports its own 1.2 and serves it.
    assert_eq!(r["version"], json!({"major":1,"minor":2}));
    assert!(r["session"].as_str().unwrap().starts_with('s'));
    // A repeated hello re-runs.
    c.hello(s.token(), "ui", "again").await;
}

#[tokio::test]
async fn op_before_hello_is_bad_request() {
    let s = Server::start();
    let mut c = s.connect().await;
    let r = c.req("draft.get", json!({"agent":"x"})).await;
    assert_eq!(err_code(&r), "bad_request");
    // Still open: hello works afterwards.
    c.hello(s.token(), "ui", "x").await;
}

#[tokio::test]
async fn missing_op_is_bad_request_with_id() {
    let s = Server::start();
    let mut c = s.client("ui", "x").await;
    c.send(json!({"t":"req","id":1,"args":{}})).await;
    let r = c.res(1).await;
    assert_eq!(err_code(&r), "bad_request");
}

#[tokio::test]
async fn unknown_op_is_bad_request() {
    let s = Server::start();
    let mut c = s.client("ui", "x").await;
    let r = c.req("frobnicate", json!({})).await;
    assert_eq!(err_code(&r), "bad_request");
}
