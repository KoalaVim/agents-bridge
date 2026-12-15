//! Linking a `session:` key to a host key through `plugin.register`.

mod common;
use common::*;
use serde_json::json;
use std::time::Duration;

async fn put(c: &mut Client, agent: &str, text: &str, base: u64) {
    c.ok("draft.put", json!({"agent":agent,"text":text,"base":base}))
        .await;
}

#[tokio::test]
async fn alias_shares_the_host_draft() {
    let s = Server::start();
    let _p = {
        let mut p = s.client("plugin", "p").await;
        let r = p
            .ok(
                "plugin.register",
                json!({"session":"session:s1","agent":"app:t1","ops":[]}),
            )
            .await;
        assert_eq!(r, json!({"agent":"app:t1"}));
        p
    };
    let mut c = s.client("ui", "c").await;
    put(&mut c, "session:s1", "via alias", 0).await;
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(g["text"], "via alias");
    let g = c.ok("draft.get", json!({"agent":"session:s1"})).await;
    assert_eq!(g["agent"], "app:t1");
    assert_eq!(g["text"], "via alias");
}

#[tokio::test]
async fn bare_session_id_is_accepted() {
    let s = Server::start();
    let mut p = s.client("plugin", "p").await;
    let r = p
        .ok(
            "plugin.register",
            json!({"session":"s9","agent":"app:t9","ops":[]}),
        )
        .await;
    assert_eq!(r["agent"], "app:t9");
    let mut c = s.client("ui", "c").await;
    let g = c.ok("draft.get", json!({"agent":"session:s9"})).await;
    assert_eq!(g["agent"], "app:t9");
    // Session only: registers under the session key itself.
    let mut q = s.client("plugin", "q").await;
    let r = q
        .ok("plugin.register", json!({"session":"s7","ops":["read"]}))
        .await;
    assert_eq!(r["agent"], "session:s7");
}

#[tokio::test]
async fn preexisting_session_draft_moves_to_host() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    put(&mut c, "session:s1", "hello", 0).await;
    let mut p = s.client("plugin", "p").await;
    p.ok(
        "plugin.register",
        json!({"session":"session:s1","agent":"app:t1","ops":[]}),
    )
    .await;
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(g["text"], "hello");
    // The session key now only exists as an alias.
    let g = c.ok("draft.get", json!({"agent":"session:s1"})).await;
    assert_eq!(g["agent"], "app:t1");
    assert_eq!(g["text"], "hello");
}

#[tokio::test]
async fn both_non_empty_merge_emits_for_host_key() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    for (i, t) in ["a", "b", "c", "d", "h"].iter().enumerate() {
        put(&mut c, "app:t1", t, i as u64).await;
    }
    put(&mut c, "session:s1", "s0", 0).await;
    put(&mut c, "session:s1", "s", 1).await;
    let mut p = s.client("plugin", "p").await;
    p.ok(
        "plugin.register",
        json!({"session":"session:s1","agent":"app:t1","ops":[]}),
    )
    .await;
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(
        (g["text"].as_str(), g["rev"].as_u64()),
        (Some("h"), Some(6))
    );
    let h = c.ok("history.list", json!({"agent":"app:t1"})).await;
    let e = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["text"] == "s")
        .expect("s in history");
    assert_eq!(e["reason"], "replaced");
    let ev = sub
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["rev"] == 6)
        .await
        .expect("draft.changed for the host key");
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["text"], "h");
}

#[tokio::test]
async fn host_empty_merge_keeps_session_text() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "x", 0).await;
    put(&mut c, "app:t1", "", 1).await;
    put(&mut c, "session:s1", "s0", 0).await;
    put(&mut c, "session:s1", "s", 1).await;
    let mut p = s.client("plugin", "p").await;
    p.ok(
        "plugin.register",
        json!({"session":"s1","agent":"app:t1","ops":[]}),
    )
    .await;
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(
        (g["text"].as_str(), g["rev"].as_u64()),
        (Some("s"), Some(3))
    );
}

#[tokio::test]
async fn write_through_alias_event_carries_canonical_key() {
    let s = Server::start();
    // Subscribed through the session key before it is linked.
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"session:s1"})).await;
    let mut p = s.client("plugin", "p").await;
    p.ok(
        "plugin.register",
        json!({"session":"session:s1","agent":"app:t1","ops":[]}),
    )
    .await;
    sub.next_event("draft.changed").await; // registration
    let mut c = s.client("ui", "writer").await;
    put(&mut c, "session:s1", "x", 0).await;
    let ev = sub
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["text"] == "x")
        .await
        .expect("event");
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["by"], "writer");
    sub.expect_no_event("draft.changed", Duration::from_millis(200))
        .await;
}
