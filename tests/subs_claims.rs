//! subscribe/unsubscribe and editor claims.

mod common;
use common::*;
use serde_json::json;
use std::time::Duration;

const QUIET: Duration = Duration::from_millis(250);

async fn put(c: &mut Client, agent: &str, text: &str) {
    c.ok(
        "draft.put",
        json!({"agent":agent,"text":text,"base":0,"force":true}),
    )
    .await;
}

#[tokio::test]
async fn subscribe_all_receives_every_agent() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    assert_eq!(sub.ok("subscribe", json!({})).await, json!({"claims":{}}));
    let mut w = s.client("ui", "w").await;
    put(&mut w, "app:t1", "a").await;
    put(&mut w, "herdr:p2", "b").await;
    assert_eq!(sub.next_event("draft.changed").await["agent"], "app:t1");
    assert_eq!(sub.next_event("draft.changed").await["agent"], "herdr:p2");
}

#[tokio::test]
async fn unsubscribe_all_stops_events() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    sub.ok("subscribe", json!({"agent":"app:t2"})).await;
    assert_eq!(sub.ok("unsubscribe", json!({})).await, json!({}));
    let mut w = s.client("ui", "w").await;
    put(&mut w, "app:t1", "a").await;
    put(&mut w, "app:t2", "b").await;
    sub.expect_no_event("draft.changed", QUIET).await;
}

#[tokio::test]
async fn unsubscribe_one_agent_and_all_flag() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    sub.ok("subscribe", json!({"agent":"app:t2"})).await;
    sub.ok("unsubscribe", json!({"agent":"app:t1"})).await;
    let mut w = s.client("ui", "w").await;
    put(&mut w, "app:t1", "a").await;
    put(&mut w, "app:t2", "b").await;
    assert_eq!(sub.next_event("draft.changed").await["agent"], "app:t2");
    sub.expect_no_event("draft.changed", QUIET).await;
    // Bad key.
    assert_eq!(
        err_code(&sub.req("subscribe", json!({"agent":"Bad:1"})).await),
        "bad_request"
    );
}

#[tokio::test]
async fn claim_taken_over_notifies_previous_claimant() {
    let s = Server::start();
    let mut a = s.client("editor", "A").await;
    let mut b = s.client("editor", "B").await;
    let r = a.ok("editor.claim", json!({"agent":"app:t1"})).await;
    assert_eq!(r, json!({"claims":{"app:t1":"A"}}));
    // Reclaiming one's own claim sends nothing.
    a.ok("editor.claim", json!({"agent":"app:t1"})).await;
    a.expect_no_event("editor.released", QUIET).await;
    let r = b.ok("editor.claim", json!({"agent":"app:t1"})).await;
    assert_eq!(r, json!({"claims":{"app:t1":"B"}}));
    let ev = a.next_event("editor.released").await;
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"], json!({}));
    b.expect_no_event("editor.released", QUIET).await;
    // Subscribers see claimants.
    let mut sub = s.client("ui", "sub").await;
    let r = sub.ok("subscribe", json!({})).await;
    assert_eq!(r, json!({"claims":{"app:t1":"B"}}));
}

#[tokio::test]
async fn release_without_claim_is_false() {
    let s = Server::start();
    let mut a = s.client("editor", "A").await;
    let mut b = s.client("editor", "B").await;
    let r = a.ok("editor.release", json!({"agent":"app:t1"})).await;
    assert_eq!(r, json!({"released":false}));
    b.ok("editor.claim", json!({"agent":"app:t1"})).await;
    // Someone else's claim is not released.
    let r = a.ok("editor.release", json!({"agent":"app:t1"})).await;
    assert_eq!(r, json!({"released":false}));
    let r = b.ok("editor.release", json!({"agent":"app:t1"})).await;
    assert_eq!(r, json!({"released":true}));
    let r = b.ok("subscribe", json!({})).await;
    assert_eq!(r, json!({"claims":{}}));
}

#[tokio::test]
async fn claims_drop_when_the_session_closes() {
    let s = Server::start();
    let mut a = s.client("editor", "A").await;
    a.ok("editor.claim", json!({"agent":"app:t1"})).await;
    drop(a);
    let mut sub = s.client("ui", "sub").await;
    for _ in 0..50 {
        if sub.ok("subscribe", json!({})).await["claims"] == json!({}) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("claim not dropped");
}
