//! The README's protocol quick start, encoded so it stays true.

mod common;
use common::*;
use serde_json::json;

const OPS: [&str; 4] = ["read", "fill", "submit", "steer"];

const OPS_MAP: fn() -> serde_json::Value =
    || json!({"read":"plugin","fill":"plugin","submit":"plugin","steer":"plugin"});

/// Plugin handshake exactly as in the README; returns the connected plugin.
async fn readme_plugin(s: &Server) -> Client {
    let mut p = s.connect().await;
    let r = p.req("hello", s.hello_args("plugin", "my-plugin")).await;
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["version"], json!({"major":1,"minor":0}));
    assert!(r["result"]["session"].is_string());
    let r = p
        .req(
            "plugin.register",
            json!({"agent":"app:t1","session":"session:s1","ops":OPS}),
        )
        .await;
    assert_eq!(
        r,
        json!({"t":"res","id":2,"ok":true,"result":{"agent":"app:t1"}})
    );
    let r = p.req("subscribe", json!({"agent":"app:t1"})).await;
    assert_eq!(
        r,
        json!({"t":"res","id":3,"ok":true,"result":{"claims":{}}})
    );
    p
}

#[tokio::test]
async fn readme_read_request() {
    let s = Server::start();
    let mut p = readme_plugin(&s).await;
    let mut other = s.client("ui", "other").await;
    let id = other
        .send_req("agent.read", json!({"agent":"app:t1"}))
        .await;
    let req = p.next_request("read").await;
    assert_eq!(
        req,
        json!({"t":"req","id":"d1","op":"read","args":{"agent":"app:t1"}})
    );
    p.reply(&req, json!({"text":"what is in the box"})).await;
    let r = other.res(id).await;
    assert_eq!(result(&r)["text"], "what is in the box");
}

#[tokio::test]
async fn readme_ui_session() {
    let s = Server::start();
    let mut p = readme_plugin(&s).await;

    let mut ui = s.connect().await;
    let r = ui.req("hello", s.hello_args("ui", "my-ui")).await;
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["version"], json!({"major":1,"minor":0}));
    let g = ui.req("draft.get", json!({"agent":"session:s1"})).await;
    assert_eq!(
        g,
        json!({"t":"res","id":2,"ok":true,
               "result":{"agent":"app:t1","text":"","rev":0,"ops":OPS_MAP()}})
    );
    let r = ui
        .req(
            "draft.put",
            json!({"agent":"app:t1","text":"fix the bug","base":0}),
        )
        .await;
    assert_eq!(
        r,
        json!({"t":"res","id":3,"ok":true,"result":{"text":"fix the bug","rev":1}})
    );

    let id = ui.send_req("agent.submit", json!({"agent":"app:t1"})).await;
    assert_eq!(id, 4);
    let req = p.next_request("submit").await;
    assert_eq!(
        req,
        json!({"t":"req","id":"d1","op":"submit","args":{"agent":"app:t1","text":"fix the bug"}})
    );
    p.reply(&req, json!({"applied":true})).await;
    let r = ui.res(id).await;
    assert_eq!(
        r,
        json!({"t":"res","id":4,"ok":true,"result":{"text":"","rev":2}})
    );
    // The plugin also saw the draft.put (rev 1) as an event; then the clear.
    let ev = p
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["rev"] == 2)
        .await
        .expect("draft.changed for rev 2");
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["text"], "");
    assert_eq!(ev["data"]["ops"], OPS_MAP());
    assert_eq!(ev["data"]["by"], "my-ui");
}
