//! driver.register and driver lifecycle events.

mod common;
use common::*;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn register_emits_draft_changed_for_old_and_new_sets() {
    let s = Server::start();
    let mut ui = s.client("ui", "ui").await;
    ui.ok("subscribe", json!({"agent":"nvim:1"})).await;
    ui.ok("subscribe", json!({"agent":"nvim:2"})).await;
    let mut d = s.client("driver", "d").await;
    d.ok("driver.register", json!({"agents":["nvim:1"]})).await;
    let e = ui.next_event("draft.changed").await;
    assert_eq!(e["agent"], "nvim:1");
    // Replace: both the dropped and the added agent change.
    d.ok("driver.register", json!({"agents":["nvim:2"]})).await;
    let mut got = vec![];
    for _ in 0..2 {
        let e = ui.next_event("draft.changed").await;
        assert!(e["data"]["ops"].is_object());
        got.push(e["agent"].as_str().unwrap().to_owned());
    }
    got.sort();
    assert_eq!(got, ["nvim:1", "nvim:2"]);
    ui.expect_no_event("draft.changed", Duration::from_millis(200))
        .await;
}

#[tokio::test]
async fn register_rejects_malformed_agents() {
    let s = Server::start();
    let mut d = s.client("driver", "d").await;
    for args in [
        json!({}),
        json!({"agents":"nvim:1"}),
        json!({"agents":[1]}),
        json!({"agents":["nvim:1","Bad"]}),
        json!({"agents":["nvim:"]}),
    ] {
        let r = d.req("driver.register", args.clone()).await;
        assert_eq!(err_code(&r), "bad_request", "{args}");
    }
    d.ok("driver.register", json!({"agents":[]})).await;
}

#[tokio::test]
async fn driver_closing_emits_draft_changed() {
    let s = Server::start();
    let mut ui = s.client("ui", "ui").await;
    ui.ok("subscribe", json!({"agent":"nvim:1"})).await;
    let d = s.client("driver", "d").await;
    let mut d = d;
    d.ok("driver.register", json!({"agents":["nvim:1"]})).await;
    ui.next_event("draft.changed").await;
    drop(d);
    let e = ui.next_event("draft.changed").await;
    assert_eq!(e["agent"], "nvim:1");
    assert!(e["data"]["ops"].is_object());
}
