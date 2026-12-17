//! HTTP sessions: streams, POSTs, lifetime and linger (SPEC.md 7.3, 7.4).

mod common;
use common::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const AGENT: &str = "app:t1";

/// POST `msg` for `client`; returns the response body as JSON.
async fn post(s: &Server, client: &str, msg: Value) -> Value {
    let r = s.rpc(client, msg).await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

/// POST a request `op` with id `id`.
async fn call(s: &Server, client: &str, op: &str, args: Value) -> Value {
    post(s, client, json!({"t":"req","id":"r","op":op,"args":args})).await
}

/// `hello` over HTTP without a token (the Bearer header authenticates).
async fn hello(s: &Server, client: &str, role: &str) -> Value {
    let r = call(
        s,
        client,
        "hello",
        json!({"version":{"major":1,"minor":0},"role":role,"name":client}),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    r
}

async fn put(c: &mut Client, text: &str, base: u64) {
    c.ok("draft.put", json!({"agent":AGENT,"text":text,"base":base}))
        .await;
}

fn fast(stream_ms: &'static str, linger_ms: &'static str) -> Server {
    Server::start_with(&[
        ("AGENTS_BRIDGE_TEST_STREAM_MS", stream_ms),
        ("AGENTS_BRIDGE_TEST_LINGER_MS", linger_ms),
    ])
}

/// A 1.0 client's `hello` over HTTP is served, and answered with 1.1.
#[tokio::test]
async fn http_hello_reports_1_1() {
    let s = Server::start();
    let r = hello(&s, "c1", "ui").await;
    assert_eq!(r["result"]["version"], json!({"major":1,"minor":1}), "{r}");
}

// ---- 2.1 stream before hello ----

#[tokio::test]
async fn stream_before_hello_gets_events_after_hello() {
    let s = Server::start();
    let mut st = s.stream("c1").await;
    assert_eq!(st.status, 200);
    assert!(st
        .header("content-type")
        .unwrap()
        .starts_with("application/x-ndjson"));
    st.expect_silence(Duration::from_millis(300)).await;
    hello(&s, "c1", "ui").await;
    let r = call(&s, "c1", "subscribe", json!({"agent":AGENT})).await;
    assert_eq!(r["ok"], true);
    let mut c = s.client("ui", "writer").await;
    put(&mut c, "hello http", 0).await;
    let ev = st.next_event("draft.changed").await;
    assert_eq!(ev["agent"], AGENT);
    assert_eq!(ev["data"]["text"], "hello http");
}

#[tokio::test]
async fn http_hello_with_wrong_token_is_unauthorized() {
    let s = Server::start();
    let r = call(
        &s,
        "c1",
        "hello",
        json!({"version":{"major":1,"minor":0},"role":"ui","token":"nope"}),
    )
    .await;
    assert_eq!(err_code(&r), "unauthorized");
    // The right token in args works too.
    let r = call(&s, "c1", "hello", s.hello_args("ui", "x")).await;
    assert_eq!(r["ok"], true, "{r}");
}

// ---- 2.2 stream lifetime ----

#[tokio::test]
async fn stream_ends_by_itself_after_its_lifetime() {
    let s = fast("300", "5000");
    let mut st = s.stream("c1").await;
    let t = Instant::now();
    st.expect_ended(Duration::from_secs(10)).await;
    let e = t.elapsed();
    assert!(e >= Duration::from_millis(250), "{e:?}");
}

#[tokio::test]
async fn second_stream_replaces_the_first() {
    let s = Server::start();
    hello(&s, "c1", "ui").await;
    call(&s, "c1", "subscribe", json!({"agent":AGENT})).await;
    let mut first = s.stream("c1").await;
    let mut second = s.stream("c1").await;
    first.expect_ended(Duration::from_secs(10)).await;
    let mut c = s.client("ui", "writer").await;
    put(&mut c, "later", 0).await;
    let ev = second.next_event("draft.changed").await;
    assert_eq!(ev["data"]["text"], "later");
}

#[tokio::test]
async fn event_between_streams_is_first_on_the_next() {
    let s = fast("300", "5000");
    hello(&s, "c1", "ui").await;
    call(&s, "c1", "subscribe", json!({"agent":AGENT})).await;
    let mut first = s.stream("c1").await;
    first.expect_ended(Duration::from_secs(10)).await;
    let mut c = s.client("ui", "writer").await;
    put(&mut c, "missed", 0).await;
    let mut second = s.stream("c1").await;
    let m = second.next_where(|_| true).await.expect("a queued message");
    assert_eq!(m["ev"], "draft.changed");
    assert_eq!(m["data"]["text"], "missed");
}

// ---- 2.3 requests ----

#[tokio::test]
async fn post_request_body_is_the_res() {
    let s = Server::start();
    hello(&s, "c1", "ui").await;
    let r = post(
        &s,
        "c1",
        json!({"t":"req","id":7,"op":"draft.get","args":{"agent":AGENT}}),
    )
    .await;
    assert_eq!(r["t"], "res");
    assert_eq!(r["id"], 7);
    assert_eq!(r["ok"], true);
    assert_eq!(r["result"]["text"], "");
}

#[tokio::test]
async fn non_hello_before_hello_is_bad_request() {
    let s = Server::start();
    let r = call(&s, "c1", "draft.get", json!({"agent":AGENT})).await;
    assert_eq!(err_code(&r), "bad_request");
}

#[tokio::test]
async fn bad_json_is_400() {
    let s = Server::start();
    let r = s.http("POST", "/v1/rpc?client=c1", Some(b"{nope")).await;
    assert_eq!(r.status, 400);
    // Valid JSON that is not a message: 200 with an error res.
    let r = s.rpc("c1", json!([1, 2])).await;
    assert_eq!(r.status, 200);
    assert_eq!(err_code(&r.json()), "bad_request");
}

#[tokio::test]
async fn oversized_body_is_413() {
    let s = Server::start();
    let big = vec![b'x'; 5 * 1024 * 1024];
    let r = s.http("POST", "/v1/rpc?client=c1", Some(&big)).await;
    assert_eq!(r.status, 413);
    // The server is still fine.
    hello(&s, "c1", "ui").await;
}

#[tokio::test]
async fn oversized_chunked_body_is_413() {
    let s = Server::start();
    let mut req = format!(
        "POST /v1/rpc?client=c1 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\
         Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        s.port(),
        s.token()
    )
    .into_bytes();
    let piece = vec![b'x'; 64 * 1024];
    for _ in 0..80 {
        req.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
        req.extend_from_slice(&piece);
        req.extend_from_slice(b"\r\n");
    }
    req.extend_from_slice(b"0\r\n\r\n");
    let r = http_raw(s.port(), &req).await;
    assert_eq!(r.status, 413);
}

#[tokio::test]
async fn plugin_over_http() {
    let s = Server::start();
    hello(&s, "pl", "plugin").await;
    let r = call(
        &s,
        "pl",
        "plugin.register",
        json!({"agent":AGENT,"ops":["read"]}),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let mut st = s.stream("pl").await;
    let mut c = s.client("ui", "caller").await;
    let id = c.send_req("agent.read", json!({"agent":AGENT})).await;
    let req = st.next_request("read").await;
    assert_eq!(req["args"], json!({"agent":AGENT}));
    let ack = post(
        &s,
        "pl",
        json!({"t":"res","id":req["id"],"ok":true,"result":{"text":"from http"}}),
    )
    .await;
    assert_eq!(ack, json!({"ok":true}));
    let r = c.res(id).await;
    assert_eq!(result(&r)["text"], "from http");
}

// ---- 2.4 lifecycle ----

#[tokio::test]
async fn long_post_keeps_the_session() {
    let s = fast("5000", "300");
    let mut p = s.plugin("p", AGENT, &["submit"]).await;
    let mut c = s.client("ui", "w").await;
    put(&mut c, "go", 0).await;
    hello(&s, "c1", "ui").await;
    let answer = tokio::spawn(async move {
        let req = p.next_request("submit").await;
        tokio::time::sleep(Duration::from_millis(1000)).await;
        p.reply(&req, json!({"applied": true})).await;
        p
    });
    let t = Instant::now();
    let r = call(&s, "c1", "agent.submit", json!({"agent":AGENT})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(t.elapsed() >= Duration::from_millis(900));
    // Same session: no "hello required".
    let r = call(&s, "c1", "draft.get", json!({"agent":AGENT})).await;
    assert_eq!(r["ok"], true, "{r}");
    let _p = answer.await.unwrap();
}

#[tokio::test]
async fn session_closes_after_linger() {
    let s = fast("300", "2000");
    let mut ui = s.client("ui", "ui").await;
    ui.ok("subscribe", json!({"agent":AGENT})).await;
    hello(&s, "pl", "plugin").await;
    let r = call(
        &s,
        "pl",
        "plugin.register",
        json!({"agent":AGENT,"ops":["read"]}),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let mut st = s.stream("pl").await;
    st.expect_ended(Duration::from_secs(10)).await;
    // Stream is gone; the linger (2000 ms) is still running.
    let ev = ui.next_where(|m| m["ev"] == "draft.changed" && m["data"]["ops"]["read"].is_null());
    assert!(
        tokio::time::timeout(Duration::from_millis(300), ev)
            .await
            .map_or(true, |m| m.is_none()),
        "plugin dropped before the linger passed"
    );
    ui.timeout = Duration::from_secs(5);
    ui.next_where(|m| m["ev"] == "draft.changed" && m["data"]["ops"]["read"].is_null())
        .await
        .expect("registration removed after the linger");
    // A request for the same id starts a fresh session.
    let r = call(&s, "pl", "draft.get", json!({"agent":AGENT})).await;
    assert_eq!(err_code(&r), "bad_request");
}

#[tokio::test]
async fn editor_call_session_closes_right_after_its_response() {
    let s = Server::start_with(&[
        ("AGENTS_BRIDGE_TEST_ROUND_TRIP_MS", "2000"),
        ("AGENTS_BRIDGE_TEST_CONFIRM_GUARD_MS", "12000"),
    ]);
    const NV: &str = "nvim:1";
    // A driver that answers every press.
    let mut d = s.client("driver", "drv").await;
    d.ok("driver.register", json!({"agents":[NV]})).await;
    d.timeout = Duration::from_secs(60);
    tokio::spawn(async move {
        while let Some(req) = d
            .next_where(|m| m["t"] == "req" && m["op"] == "driver.press")
            .await
        {
            d.reply(&req, json!({})).await;
        }
    });
    let file = s.tmp.path().join("box");
    std::fs::write(&file, "old").unwrap();
    let file = file.to_str().unwrap().to_owned();
    // Make the agent editor-seen.
    let mut seen = s.client("editor-call", "seen").await;
    let r = seen
        .req("editor.call", json!({"agent":NV,"file":file}))
        .await;
    assert_eq!(result(&r), &json!({"fallback":true}));
    drop(seen);
    let mut ui = s.client("ui", "ui").await;
    ui.ok("subscribe", json!({"agent":NV})).await;
    let mut caller = s.client("ui", "caller").await;
    let id = caller
        .send_req("agent.fill", json!({"agent":NV,"text":"new"}))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The editor command, by hand, over HTTP.
    hello(&s, "ec", "editor-call").await;
    let t = Instant::now();
    let r = call(&s, "ec", "editor.call", json!({"agent":NV,"file":file})).await;
    assert_eq!(result(&r), &json!({"write":"new"}), "{r}");
    ui.next_event("delivered").await;
    assert!(
        t.elapsed() < Duration::from_millis(6000),
        "waited for linger or guard: {:?}",
        t.elapsed()
    );
    assert_eq!(result(&caller.res(id).await), &json!({}));
    // The session is gone: a new one needs hello.
    let r = call(&s, "ec", "draft.get", json!({"agent":NV})).await;
    assert_eq!(err_code(&r), "bad_request");
}

// ---- shutdown ----

#[tokio::test]
async fn shutdown_over_http_with_open_stream() {
    let mut s = Server::start();
    hello(&s, "c1", "ui").await;
    let mut st = s.stream("c1").await;
    let r = call(&s, "c1", "shutdown", json!({})).await;
    assert_eq!(r["ok"], true, "{r}");
    st.expect_ended(Duration::from_secs(10)).await;
    assert!(
        s.wait_exit(Duration::from_secs(8)).is_some(),
        "server did not exit promptly"
    );
}
