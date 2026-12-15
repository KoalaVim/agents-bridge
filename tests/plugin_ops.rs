//! plugin.register, agent.* on the plugin path, daemon-to-client requests.

mod common;
use common::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(250);
const FAST: [(&str, &str); 1] = [("AGENTS_BRIDGE_TEST_REPLY_TIMEOUT_MS", "300")];

async fn put(c: &mut Client, agent: &str, text: &str, base: u64) {
    c.ok("draft.put", json!({"agent":agent,"text":text,"base":base}))
        .await;
}

async fn draft(c: &mut Client, agent: &str) -> (String, u64) {
    let g = c.ok("draft.get", json!({"agent":agent})).await;
    (
        g["text"].as_str().unwrap().to_owned(),
        g["rev"].as_u64().unwrap(),
    )
}

// ---- registration ----

#[tokio::test]
async fn register_needs_a_key_and_valid_args() {
    let s = Server::start();
    let mut p = s.client("plugin", "p").await;
    for args in [
        json!({"ops":["read"]}),
        json!({"agent":"session:x","ops":["read"]}),
        json!({"agent":"Bad:1","ops":["read"]}),
        json!({"agent":"app:t1","ops":"read"}),
        json!({"agent":"app:t1"}),
        json!({"session":"","ops":[]}),
    ] {
        let r = p.req("plugin.register", args.clone()).await;
        assert_eq!(err_code(&r), "bad_request", "{args}");
    }
}

#[tokio::test]
async fn unknown_op_is_dropped_and_ops_map_reports_adapters() {
    let s = Server::start();
    let _p = s.plugin("p", "app:t1", &["read", "teleport"]).await;
    let mut c = s.client("ui", "c").await;
    let r = c.ok("agent.ops", json!({"agent":"app:t1"})).await;
    assert_eq!(
        r,
        json!({"agent":"app:t1","ops":{"read":"plugin","fill":null,"submit":null,"steer":null}})
    );
    let _q = s.plugin("q", "app:t2", &["read", "submit"]).await;
    let r = c.ok("agent.ops", json!({"agent":"app:t2"})).await;
    assert_eq!(
        r["ops"],
        json!({"read":"plugin","fill":null,"submit":"plugin","steer":null})
    );
    let g = c.ok("draft.get", json!({"agent":"app:t2"})).await;
    assert_eq!(g["ops"], r["ops"]);
}

#[tokio::test]
async fn registration_emits_draft_changed_with_ops() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    let _p = s.plugin("p", "app:t1", &["fill"]).await;
    let ev = sub.next_event("draft.changed").await;
    assert_eq!(ev["agent"], "app:t1");
    assert_eq!(ev["data"]["ops"]["fill"], "plugin");
    assert!(ev["data"].get("by").is_none());
}

#[tokio::test]
async fn plugin_leaves_reports_null_ops() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    let p = s.plugin("p", "app:t1", &["read", "submit"]).await;
    sub.next_event("draft.changed").await;
    drop(p);
    let ev = sub.next_event("draft.changed").await;
    assert_eq!(
        ev["data"]["ops"],
        json!({"read":null,"fill":null,"submit":null,"steer":null})
    );
}

#[tokio::test]
async fn plugin_restart_routes_to_newest_and_fails_old_pending() {
    let s = Server::start();
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    let mut p1 = s.plugin("p1", "app:t1", &["read"]).await;
    sub.next_event("draft.changed").await;
    let mut c = s.client("ui", "c").await;
    let id = c.send_req("agent.read", json!({"agent":"app:t1"})).await;
    p1.next_request("read").await; // pending on P1, never answered
    let mut p2 = s.plugin("p2", "app:t1", &["read", "fill"]).await;
    // P1's pending request fails right away (well before the reply timeout).
    let r = c.res(id).await;
    assert_eq!(err_code(&r), "unavailable");
    let ev = sub.next_event("draft.changed").await;
    assert_eq!(ev["data"]["ops"]["fill"], "plugin");
    // A new read goes to P2 only.
    let id = c.send_req("agent.read", json!({"agent":"app:t1"})).await;
    let req = p2.next_request("read").await;
    assert_eq!(req["args"], json!({"agent":"app:t1"}));
    p2.reply(&req, json!({"text":"from p2"})).await;
    assert_eq!(result(&c.res(id).await)["text"], "from p2");
    p1.expect_silence(QUIET).await;
}

// ---- adapter choice ----

#[tokio::test]
async fn ops_without_adapter_are_unsupported() {
    let s = Server::start();
    let mut c = s.client("ui", "c").await;
    for op in ["agent.read", "agent.fill", "agent.submit", "agent.steer"] {
        let r = c.req(op, json!({"agent":"app:t1","text":"x"})).await;
        assert_eq!(err_code(&r), "unsupported", "{op}");
    }
    // A plugin that did not declare the op.
    let _p = s.plugin("p", "app:t2", &["read"]).await;
    let r = c
        .req("agent.steer", json!({"agent":"app:t2","text":"x"}))
        .await;
    assert_eq!(err_code(&r), "unsupported");
    let r = c.req("agent.read", json!({})).await;
    assert_eq!(err_code(&r), "bad_request");
}

// ---- read ----

#[tokio::test]
async fn read_replaces_the_draft() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["read"]).await;
    let mut sub = s.client("ui", "sub").await;
    let mut c = s.client("ui", "reader").await;
    put(&mut c, "app:t1", "a", 0).await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    let id = c.send_req("agent.read", json!({"agent":"app:t1"})).await;
    let req = p.next_request("read").await;
    assert_eq!(req["args"], json!({"agent":"app:t1"}));
    p.reply(&req, json!({"text":"b","cursor":1})).await;
    let r = c.res(id).await;
    assert_eq!(result(&r), &json!({"text":"b","rev":2}));
    let h = c.ok("history.list", json!({"agent":"app:t1"})).await;
    assert_eq!(h["entries"][0]["text"], "a");
    assert_eq!(h["entries"][0]["reason"], "replaced");
    let ev = sub
        .next_where(|m| m["ev"] == "draft.changed" && m["data"]["rev"] == 2)
        .await
        .unwrap();
    assert_eq!(ev["data"]["by"], "reader");
}

#[tokio::test]
async fn read_with_same_text_keeps_rev_and_is_silent() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["read"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "a", 0).await;
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    let id = c.send_req("agent.read", json!({"agent":"app:t1"})).await;
    let req = p.next_request("read").await;
    p.reply(&req, json!({"text":"a"})).await;
    assert_eq!(result(&c.res(id).await), &json!({"text":"a","rev":1}));
    sub.expect_no_event("draft.changed", QUIET).await;
}

#[tokio::test]
async fn read_reply_without_text_is_unavailable() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["read"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "a", 0).await;
    let id = c.send_req("agent.read", json!({"agent":"app:t1"})).await;
    let req = p.next_request("read").await;
    p.reply(&req, json!({"text":7})).await;
    assert_eq!(err_code(&c.res(id).await), "unavailable");
    assert_eq!(draft(&mut c, "app:t1").await, ("a".into(), 1));
}

// ---- fill ----

#[tokio::test]
async fn fill_applied_and_not_applied() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["fill"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "draft text", 0).await;
    // Without text: the current draft is sent.
    let id = c.send_req("agent.fill", json!({"agent":"app:t1"})).await;
    let req = p.next_request("fill").await;
    assert_eq!(req["args"], json!({"agent":"app:t1","text":"draft text"}));
    p.reply(&req, json!({"applied":true})).await;
    assert_eq!(result(&c.res(id).await), &json!({}));
    // With text.
    let id = c
        .send_req("agent.fill", json!({"agent":"app:t1","text":"given"}))
        .await;
    let req = p.next_request("fill").await;
    assert_eq!(req["args"]["text"], "given");
    p.reply(&req, json!({"applied":false,"reason":"busy"}))
        .await;
    let r = c.res(id).await;
    assert_eq!(err_code(&r), "not_applied");
    assert_eq!(r["error"]["data"], json!({"reason":"busy"}));
    // No reason: still not_applied, reason null.
    let id = c.send_req("agent.fill", json!({"agent":"app:t1"})).await;
    let req = p.next_request("fill").await;
    p.reply(&req, json!({"applied":false})).await;
    let r = c.res(id).await;
    assert_eq!(err_code(&r), "not_applied");
    assert_eq!(r["error"]["data"], json!({"reason":null}));
    // Reply without `applied`.
    let id = c.send_req("agent.fill", json!({"agent":"app:t1"})).await;
    let req = p.next_request("fill").await;
    p.reply(&req, json!({"ok":true})).await;
    assert_eq!(err_code(&c.res(id).await), "unavailable");
    // Draft never changes.
    assert_eq!(draft(&mut c, "app:t1").await, ("draft text".into(), 1));
    // Non-string text.
    let r = c
        .req("agent.fill", json!({"agent":"app:t1","text":3}))
        .await;
    assert_eq!(err_code(&r), "bad_request");
}

// ---- submit / steer ----

#[tokio::test]
async fn blank_submit_is_bad_request_without_contacting_plugin() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["submit", "steer"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "  ", 0).await;
    let r = c.req("agent.submit", json!({"agent":"app:t1"})).await;
    assert_eq!(err_code(&r), "bad_request");
    let r = c
        .req("agent.steer", json!({"agent":"app:t1","text":""}))
        .await;
    assert_eq!(err_code(&r), "bad_request");
    p.expect_silence(QUIET).await;
}

#[tokio::test]
async fn successful_steer_clears_the_draft() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["steer"]).await;
    let mut c = s.client("ui", "steerer").await;
    put(&mut c, "app:t1", "x", 0).await;
    put(&mut c, "app:t1", "go", 1).await;
    let mut sub = s.client("ui", "sub").await;
    sub.ok("subscribe", json!({"agent":"app:t1"})).await;
    let id = c.send_req("agent.steer", json!({"agent":"app:t1"})).await;
    let req = p.next_request("steer").await;
    assert_eq!(req["args"], json!({"agent":"app:t1","text":"go"}));
    p.reply(&req, json!({"applied":true})).await;
    assert_eq!(result(&c.res(id).await), &json!({"text":"","rev":3}));
    let ev = sub.next_event("draft.changed").await;
    assert_eq!(ev["data"]["text"], "");
    assert_eq!(ev["data"]["rev"], 3);
    assert_eq!(ev["data"]["by"], "steerer");
}

#[tokio::test]
async fn submit_with_explicit_text_and_refusal() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["submit"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "keep me", 0).await;
    let id = c
        .send_req("agent.submit", json!({"agent":"app:t1","text":"other"}))
        .await;
    let req = p.next_request("submit").await;
    assert_eq!(req["args"]["text"], "other");
    p.reply(&req, json!({"applied":false,"reason":"busy"}))
        .await;
    let r = c.res(id).await;
    assert_eq!(err_code(&r), "not_applied");
    assert_eq!(draft(&mut c, "app:t1").await, ("keep me".into(), 1));
}

// ---- protocol ----

#[tokio::test]
async fn slow_submit_does_not_block_later_requests() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["submit"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "go", 0).await;
    let sid = c.send_req("agent.submit", json!({"agent":"app:t1"})).await;
    let req = p.next_request("submit").await;
    let gid = c.send_req("draft.get", json!({"agent":"app:t1"})).await;
    // draft.get answers while the submit still waits.
    assert_eq!(result(&c.res(gid).await)["text"], "go");
    let old = std::mem::replace(&mut c.timeout, Duration::from_millis(200));
    assert!(c
        .next_where(|m| m["t"] == "res" && m["id"] == json!(sid))
        .await
        .is_none());
    c.timeout = old;
    p.reply(&req, json!({"applied":true})).await;
    assert_eq!(result(&c.res(sid).await)["rev"], 2);
}

#[tokio::test]
async fn silent_plugin_times_out_unavailable() {
    let s = Server::start_with(&FAST);
    let _p = s.plugin("p", "app:t1", &["submit"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "go", 0).await;
    let t = Instant::now();
    let r = c.req("agent.submit", json!({"agent":"app:t1"})).await;
    assert_eq!(err_code(&r), "unavailable");
    assert!(t.elapsed() >= Duration::from_millis(250));
    assert!(t.elapsed() < Duration::from_secs(4));
    assert_eq!(draft(&mut c, "app:t1").await, ("go".into(), 1));
}

#[tokio::test]
async fn plugin_error_codes() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["fill"]).await;
    let mut c = s.client("ui", "c").await;
    let id = c
        .send_req("agent.fill", json!({"agent":"app:t1","text":"x"}))
        .await;
    let req = p.next_request("fill").await;
    p.reply_err(&req, "not_applied").await;
    assert_eq!(err_code(&c.res(id).await), "not_applied");
    // No code, then an unknown code: both become unavailable.
    for error in [
        json!({"message":"boom"}),
        json!({"code":"weird","message":"x"}),
    ] {
        let id = c
            .send_req("agent.fill", json!({"agent":"app:t1","text":"x"}))
            .await;
        let req = p.next_request("fill").await;
        p.send(json!({"t":"res","id":req["id"],"ok":false,"error":error}))
            .await;
        assert_eq!(err_code(&c.res(id).await), "unavailable");
    }
}

#[tokio::test]
async fn plugin_disconnect_mid_request_fails_and_keeps_draft() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["submit"]).await;
    let mut c = s.client("ui", "c").await;
    put(&mut c, "app:t1", "go", 0).await;
    let id = c.send_req("agent.submit", json!({"agent":"app:t1"})).await;
    p.next_request("submit").await;
    drop(p);
    assert_eq!(err_code(&c.res(id).await), "unavailable");
    assert_eq!(draft(&mut c, "app:t1").await, ("go".into(), 1));
}

#[tokio::test]
async fn daemon_request_ids_are_d_numbered() {
    let s = Server::start();
    let mut p = s.plugin("p", "app:t1", &["fill"]).await;
    let mut c = s.client("ui", "c").await;
    for n in 1..=2 {
        let id = c
            .send_req("agent.fill", json!({"agent":"app:t1","text":"x"}))
            .await;
        let req = p.next_request("fill").await;
        assert_eq!(req["id"], Value::String(format!("d{n}")));
        p.reply(&req, json!({"applied":true})).await;
        c.res(id).await;
    }
}
