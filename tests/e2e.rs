//! End to end: a fake plugin and ui clients against a real server.

mod common;
use common::*;
use serde_json::json;

const ALL: [&str; 4] = ["read", "fill", "submit", "steer"];

fn all_plugin() -> serde_json::Value {
    json!({"read":"plugin","fill":"plugin","submit":"plugin","steer":"plugin"})
}

#[tokio::test]
async fn aliasing_events_and_submit() {
    let s = Server::start();
    let mut ui = s.client("ui", "ui").await;
    let mut watcher = s.client("ui", "watcher").await;

    // 1. A draft written through the session key before the plugin exists.
    ui.ok(
        "draft.put",
        json!({"agent":"session:s1","text":"early","base":0}),
    )
    .await;
    watcher.ok("subscribe", json!({"agent":"session:s1"})).await;

    let mut p = s.client("plugin", "fake").await;
    let r = p
        .ok(
            "plugin.register",
            json!({"agent":"app:t1","session":"session:s1","ops":ALL}),
        )
        .await;
    assert_eq!(r["agent"], "app:t1");

    let a = ui.ok("draft.get", json!({"agent":"session:s1"})).await;
    let b = ui.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(a, b);
    assert_eq!(a["agent"], "app:t1");
    assert_eq!(a["text"], "early");
    assert_eq!(a["ops"], all_plugin());
    let rev = a["rev"].as_u64().unwrap();

    // 2. Events carry the canonical key, whichever key wrote.
    let ev = watcher.next_event("draft.changed").await; // registration
    assert_eq!(ev["agent"], "app:t1");
    ui.ok(
        "draft.put",
        json!({"agent":"session:s1","text":"via session","base":rev}),
    )
    .await;
    let ev = watcher.next_event("draft.changed").await;
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["text"], "via session");
    ui.ok(
        "draft.put",
        json!({"agent":"app:t1","text":"via host","base":rev + 1}),
    )
    .await;
    let ev = watcher.next_event("draft.changed").await;
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["text"], "via host");
    let rev = ev["data"]["rev"].as_u64().unwrap();

    // 3. Submit through the alias clears the draft.
    let id = ui
        .send_req("agent.submit", json!({"agent":"session:s1"}))
        .await;
    let req = p.next_request("submit").await;
    assert_eq!(req["args"], json!({"agent":"app:t1","text":"via host"}));
    p.reply(&req, json!({"applied":true})).await;
    let r = ui.res(id).await;
    assert_eq!(result(&r), &json!({"text":"","rev":rev + 1}));
    let ev = watcher.next_event("draft.changed").await;
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["text"], "");
    assert_eq!(ev["data"]["rev"], rev + 1);
    let g = ui.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(
        (g["text"].as_str(), g["rev"].as_u64()),
        (Some(""), Some(rev + 1))
    );
}

#[tokio::test]
async fn restart_keeps_drafts_but_not_claims_or_plugins() {
    let s = Server::start();
    let mut c = s.client("ui", "ui").await;
    c.ok("draft.put", json!({"agent":"app:t1","text":"one","base":0}))
        .await;
    c.ok(
        "draft.put",
        json!({"agent":"app:t1","text":"two","base":1,"force":true}),
    )
    .await;
    let before = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    let hist = c.ok("history.list", json!({"agent":"app:t1"})).await;
    assert_eq!(hist["entries"].as_array().unwrap().len(), 1);
    assert_eq!(before["text"], "two");
    let _p = s.plugin("fake", "app:t1", &ALL).await;
    c.ok("editor.claim", json!({"agent":"app:t1"})).await;
    drop(c);

    let (old_port, old_token) = (s.port(), s.token().to_owned());
    let s = s.restart();
    assert!(s.port() != old_port || s.token() != old_token);

    let mut c = s.client("ui", "ui").await;
    let after = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(after["text"], before["text"]);
    assert_eq!(after["rev"], before["rev"]);
    let hist2 = c.ok("history.list", json!({"agent":"app:t1"})).await;
    assert_eq!(hist2, hist);
    assert_eq!(c.ok("subscribe", json!({})).await, json!({"claims":{}}));
    let ops = c.ok("agent.ops", json!({"agent":"app:t1"})).await;
    assert_eq!(
        ops["ops"],
        json!({"read":null,"fill":null,"submit":null,"steer":null})
    );
}
