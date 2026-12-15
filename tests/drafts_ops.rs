//! draft.get/put, history.* and key handling over the wire.

mod common;
use common::*;
use serde_json::json;
use std::time::Duration;

const QUIET: Duration = Duration::from_millis(250);

#[tokio::test]
async fn fresh_agent_and_unknown_field() {
    let s = Server::start();
    let mut c = s.client("ui", "u").await;
    let r = c
        .ok("draft.get", json!({"agent": "app:t1", "foo": 1}))
        .await;
    assert_eq!(
        r,
        json!({"agent":"app:t1","text":"","rev":0,
               "ops":{"read":null,"fill":null,"submit":null,"steer":null}})
    );
}

#[tokio::test]
async fn ui_role_writes_a_draft_and_name_is_in_by() {
    let s = Server::start();
    let mut sub = s.client("editor", "watcher").await;
    sub.ok("subscribe", json!({"agent": "app:t1"})).await;
    let mut ui = s.client("ui", "nvim").await;
    let r = ui
        .ok("draft.put", json!({"agent":"app:t1","text":"hi","base":0}))
        .await;
    assert_eq!(r, json!({"text":"hi","rev":1}));
    let ev = sub.next_event("draft.changed").await;
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["by"], "nvim");
    assert_eq!(ev["data"]["text"], "hi");
    assert_eq!(ev["data"]["rev"], 1);
    assert!(ev["data"]["ops"].is_object());
}

#[tokio::test]
async fn equal_text_with_stale_base_is_ok_and_silent() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({})).await;
    let mut c = s.client("ui", "c").await;
    for (t, b) in [("x", 0), ("y", 1), ("a", 2)] {
        c.ok("draft.put", json!({"agent":"app:t1","text":t,"base":b}))
            .await;
    }
    for _ in 0..3 {
        sub.next_event("draft.changed").await;
    }
    let r = c
        .ok("draft.put", json!({"agent":"app:t1","text":"a","base":1}))
        .await;
    assert_eq!(r, json!({"text":"a","rev":3}));
    sub.expect_no_event("draft.changed", QUIET).await;
}

#[tokio::test]
async fn stale_base_conflicts_with_current_draft() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for (t, b) in [("x", 0), ("y", 1), ("a", 2)] {
        c.ok("draft.put", json!({"agent":"app:t1","text":t,"base":b}))
            .await;
    }
    let r = c
        .req("draft.put", json!({"agent":"app:t1","text":"b","base":2}))
        .await;
    assert_eq!(err_code(&r), "conflict");
    assert_eq!(r["error"]["data"], json!({"text":"a","rev":3}));
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(
        (g["text"].as_str(), g["rev"].as_u64()),
        (Some("a"), Some(3))
    );
}

#[tokio::test]
async fn forced_write_goes_to_history() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for (t, b) in [("x", 0), ("y", 1), ("a", 2)] {
        c.ok("draft.put", json!({"agent":"app:t1","text":t,"base":b}))
            .await;
    }
    let r = c
        .ok(
            "draft.put",
            json!({"agent":"app:t1","text":"b","base":0,"force":true}),
        )
        .await;
    assert_eq!(r, json!({"text":"b","rev":4}));
    let h = c.ok("history.list", json!({"agent":"app:t1"})).await;
    assert_eq!(h["entries"][0]["text"], "a");
    assert_eq!(h["entries"][0]["reason"], "forced");
    assert!(h["entries"][0]["id"].is_u64() && h["entries"][0]["at"].is_u64());
}

#[tokio::test]
async fn bad_argument_types_are_bad_request() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for args in [
        json!({"agent":"app:t1","text":"a","base":"3"}),
        json!({"agent":"app:t1","text":"a","base":-1}),
        json!({"agent":"app:t1","text":"a","base":1.5}),
        json!({"agent":"app:t1","text":"a"}),
        json!({"agent":"app:t1","text":5,"base":0}),
        json!({"agent":"app:t1","base":0}),
        json!({"agent":"app:t1","text":"a","base":0,"force":"yes"}),
    ] {
        let r = c.req("draft.put", args.clone()).await;
        assert_eq!(err_code(&r), "bad_request", "{args}");
    }
    let g = c.ok("draft.get", json!({"agent":"app:t1"})).await;
    assert_eq!(g["rev"], 0);
}

#[tokio::test]
async fn restore_and_unknown_id() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent": "app:t1"})).await;
    let mut c = s.client("ui", "restorer").await;
    c.ok("draft.put", json!({"agent":"app:t1","text":"old","base":0}))
        .await;
    c.ok(
        "draft.put",
        json!({"agent":"app:t1","text":"cur","base":0,"force":true}),
    )
    .await;
    let h = c.ok("history.list", json!({"agent":"app:t1"})).await;
    let id = h["entries"][0]["id"].as_u64().unwrap();
    assert_eq!(h["entries"][0]["text"], "old");
    let r = c
        .ok("history.restore", json!({"agent":"app:t1","id":id}))
        .await;
    assert_eq!(r, json!({"text":"old","rev":3}));
    let h = c.ok("history.list", json!({"agent":"app:t1"})).await;
    assert_eq!(h["entries"][0]["text"], "cur");
    assert_eq!(h["entries"][0]["reason"], "restored");
    // Event for the restore carries rev 3 and `by`.
    let ev = sub
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["rev"] == 3)
        .await
        .expect("restore event");
    assert_eq!(ev["data"]["by"], "restorer");

    let r = c
        .req("history.restore", json!({"agent":"app:t1","id":999}))
        .await;
    assert_eq!(err_code(&r), "bad_request");
    let r = c
        .req("history.restore", json!({"agent":"app:t1","id":"1"}))
        .await;
    assert_eq!(err_code(&r), "bad_request");
}

#[tokio::test]
async fn history_is_capped_at_20() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for i in 0..22 {
        c.ok(
            "draft.put",
            json!({"agent":"app:t1","text":format!("t{i}"),"base":0,"force":true}),
        )
        .await;
    }
    let h = c.ok("history.list", json!({"agent":"app:t1"})).await;
    let e = h["entries"].as_array().unwrap();
    assert_eq!(e.len(), 20);
    assert_eq!(e[0]["text"], "t20");
    assert!(e.iter().all(|x| x["text"] != "t0"));
}

#[tokio::test]
async fn key_forms() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    // Scoped key accepted and kept.
    let r = c
        .ok("draft.get", json!({"agent":"app:t1@/tmp/hc.sock"}))
        .await;
    assert_eq!(r["agent"], "app:t1@/tmp/hc.sock");
    // Empty scope is the same agent as no scope.
    c.ok(
        "draft.put",
        json!({"agent":"herdr:p1@","text":"z","base":0}),
    )
    .await;
    let r = c.ok("draft.get", json!({"agent":"herdr:p1"})).await;
    assert_eq!(
        (r["agent"].as_str(), r["text"].as_str()),
        (Some("herdr:p1"), Some("z"))
    );
    // Session key keeps everything after `session:`.
    let r = c.ok("draft.get", json!({"agent":"session:abc@def"})).await;
    assert_eq!(r["agent"], "session:abc@def");
}

#[tokio::test]
async fn malformed_keys_are_bad_request() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for agent in [
        json!("Herdr:1"),
        json!("app:"),
        json!("nocolon"),
        json!(5),
        json!(null),
    ] {
        let r = c.req("draft.get", json!({"agent": agent})).await;
        assert_eq!(err_code(&r), "bad_request", "{agent}");
    }
    let r = c.req("draft.get", json!({})).await;
    assert_eq!(err_code(&r), "bad_request");
    let r = c.req("history.list", json!({"agent":"app:"})).await;
    assert_eq!(err_code(&r), "bad_request");
}
