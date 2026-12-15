//! Identical events across transports (http-transport spec, "Side by side";
//! SPEC.md 13: "JSON-lines and HTTP sessions receive identical events").

mod common;
use common::*;
use serde_json::{json, Value};

const AGENT: &str = "app:t1";

/// POST a request over HTTP and return its `res`, asserting success.
async fn http_ok(s: &Server, client: &str, id: u64, op: &str, args: Value) -> Value {
    let r = s
        .rpc(client, json!({"t":"req","id":id,"op":op,"args":args}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let res = r.json();
    assert_eq!(res["id"], json!(id), "{res}");
    result(&res).clone()
}

#[tokio::test]
async fn jsonl_and_http_subscribers_receive_identical_events() {
    let s = Server::start();

    // JSON-lines subscriber.
    let mut jl = s.client("ui", "jl").await;
    jl.ok("subscribe", json!({"agent": AGENT})).await;

    // HTTP subscriber: stream first, then hello and subscribe over POST.
    let mut st = s.stream("web").await;
    assert_eq!(st.status, 200);
    http_ok(
        &s,
        "web",
        1,
        "hello",
        json!({"version":{"major":1,"minor":0},"role":"ui","name":"web"}),
    )
    .await;
    http_ok(&s, "web", 2, "subscribe", json!({"agent": AGENT})).await;

    // A third client writes the draft twice.
    let mut w = s.client("ui", "writer").await;
    w.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "one", "base": 0}),
    )
    .await;
    w.ok(
        "draft.put",
        json!({"agent": AGENT, "text": "two", "base": 1}),
    )
    .await;

    let mut from_jl = Vec::new();
    let mut from_http = Vec::new();
    for _ in 0..2 {
        from_jl.push(jl.next_event("draft.changed").await);
        from_http.push(st.next_event("draft.changed").await);
    }
    assert_eq!(from_jl, from_http, "events differ across transports");
    assert_eq!(from_jl[0]["data"]["text"], "one");
    assert_eq!(from_jl[1]["data"]["text"], "two");
    assert_eq!(from_jl[1]["data"]["by"], "writer");

    // Nothing else (no extra or duplicated messages) on either side.
    let quiet = std::time::Duration::from_millis(200);
    jl.expect_silence(quiet).await;
    st.expect_silence(quiet).await;
}
