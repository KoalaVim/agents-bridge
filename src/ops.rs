//! Client-to-daemon op dispatch (SPEC.md 8.5) and the `hello` handshake.

use crate::agent_ops::{self, OpFuture};
use crate::blog;
use crate::keys::AgentKey;
use crate::log::Level;
use crate::now_ms;
use crate::proto::{
    BridgeError, ErrorCode, OpResult, Outgoing, Role, PROTOCOL_MAJOR, PROTOCOL_MINOR,
};
use crate::session::SessionId;
use crate::state::{Bridge, State};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use subtle::ConstantTimeEq;

/// A failed `hello`. `close` means the transport must close the connection
/// after flushing the error reply.
#[derive(Debug)]
pub struct HelloError {
    pub error: BridgeError,
    pub close: bool,
}

/// Handle `hello {version, role, name?, token}` for `session` (SPEC.md 8.3).
/// Checks in order: token, major version, role. A repeated `hello` on a
/// ready session simply re-runs and may change role and name.
pub fn hello(bridge: &Bridge, session: &SessionId, args: &Value) -> Result<Value, HelloError> {
    let r = hello_inner(bridge, session, args);
    if let Err(e) = &r {
        blog!(
            Level::Info,
            "hello.rejected",
            session = session,
            code = e.error.code.as_str(),
            reason = &e.error.message
        );
    }
    r
}

fn hello_inner(bridge: &Bridge, session: &SessionId, args: &Value) -> Result<Value, HelloError> {
    let fail = |error: BridgeError, close: bool| HelloError { error, close };

    let token_ok = args
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|t| bool::from(t.as_bytes().ct_eq(bridge.token.as_bytes())));
    if !token_ok {
        return Err(fail(
            BridgeError::new(ErrorCode::Unauthorized, "missing or wrong token"),
            true,
        ));
    }

    let Some(major) = args
        .get("version")
        .and_then(|v| v.get("major"))
        .and_then(Value::as_u64)
    else {
        return Err(fail(
            BridgeError::bad_request("hello needs version {major, minor}"),
            false,
        ));
    };
    if major != PROTOCOL_MAJOR {
        return Err(fail(
            BridgeError::new(ErrorCode::Version, "unsupported protocol major version")
                .with_data(json!({"speaks": [PROTOCOL_MAJOR]})),
            true,
        ));
    }

    let Some(role) = args
        .get("role")
        .and_then(Value::as_str)
        .and_then(Role::parse)
    else {
        return Err(fail(
            BridgeError::bad_request("unknown or missing role"),
            false,
        ));
    };
    let name = match args.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(n)) => Some(n.clone()),
        Some(_) => {
            return Err(fail(
                BridgeError::bad_request("name must be a string"),
                false,
            ))
        }
    };

    let mut st = bridge.lock();
    let Some(s) = st.sessions.get_mut(session) else {
        return Err(fail(BridgeError::unavailable("session closed"), true));
    };
    s.role = Some(role);
    s.name = name.unwrap_or_else(|| s.id.clone());
    blog!(
        Level::Info,
        "hello",
        session = &s.id,
        role = role.as_str(),
        name = &s.name,
        transport = s.transport,
        client = s.client.as_deref().unwrap_or("-")
    );
    Ok(json!({
        "version": {"major": PROTOCOL_MAJOR, "minor": PROTOCOL_MINOR},
        "session": s.id,
    }))
}

/// The `agent` arg as a key; missing, non-string or malformed is `bad_request`.
pub fn agent_arg(args: &Value) -> Result<AgentKey, BridgeError> {
    match args.get("agent") {
        Some(Value::String(s)) => AgentKey::parse(s),
        _ => Err(BridgeError::bad_request("agent (string key) is required")),
    }
}

/// Like [`agent_arg`] but `None` when absent or null.
fn opt_agent_arg(args: &Value) -> Result<Option<AgentKey>, BridgeError> {
    match args.get("agent") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => agent_arg(args).map(Some),
    }
}

/// Parse `agent`, resolve aliases and create the entry on first use.
/// Returns the key as given (normalised) and the canonical key.
pub fn agent_entry(st: &mut State, args: &Value) -> Result<(AgentKey, String), BridgeError> {
    let key = agent_arg(args)?;
    let canonical = st.canonical(&key);
    st.entry(&canonical, now_ms());
    Ok((key, canonical))
}

/// Display name of a session, for `by`.
pub fn name_of(st: &State, session: &str) -> Option<String> {
    st.sessions.get(session).map(|s| s.name.clone())
}

fn text_rev(st: &State, canonical: &str) -> Value {
    let d = &st.agents[canonical].draft;
    json!({"text": d.text, "rev": d.rev})
}

/// Dispatch one client request (after `hello`) to its op.
///
/// Not `async`: each op's synchronous part (state changes, choosing a route,
/// enqueueing an editor round trip) runs before this returns, so a
/// transport that calls `dispatch` for each request in arrival order and
/// then spawns the returned future keeps a connection's requests ordered.
/// Every transport must do exactly that.
pub fn dispatch(bridge: &Arc<Bridge>, session: &SessionId, op: &str, args: Value) -> OpFuture {
    let started = Instant::now();
    let agent = args
        .get("agent")
        .and_then(Value::as_str)
        .unwrap_or("-")
        .to_owned();
    let fut = dispatch_op(bridge, session, op, args);
    let (session, op) = (session.clone(), op.to_owned());
    Box::pin(async move {
        let r = fut.await;
        let ms = started.elapsed().as_millis();
        match &r {
            Ok(_) => blog!(
                Level::Debug,
                "req",
                session = &session,
                op = &op,
                agent = &agent,
                ms = ms,
                result = "ok"
            ),
            Err(e) => blog!(
                Level::Info,
                "req.failed",
                session = &session,
                op = &op,
                agent = &agent,
                ms = ms,
                code = e.code.as_str(),
                reason = &e.message
            ),
        }
        r
    })
}

fn dispatch_op(bridge: &Arc<Bridge>, session: &SessionId, op: &str, args: Value) -> OpFuture {
    let now = |r: OpResult| -> OpFuture { Box::pin(std::future::ready(r)) };
    let r = match op {
        // The connection layer requests the actual shutdown after queueing
        // this reply (see `jsonl::handle_line`), so the reply is never lost.
        "shutdown" => Ok(json!({})),
        "subscribe" => subscribe(bridge, session, &args),
        "unsubscribe" => unsubscribe(bridge, session, &args),
        "draft.get" => draft_get(bridge, &args),
        "draft.put" => draft_put(bridge, session, &args),
        "history.list" => history_list(bridge, &args),
        "history.restore" => history_restore(bridge, session, &args),
        "editor.claim" => editor_claim(bridge, session, &args),
        "editor.release" => editor_release(bridge, session, &args),
        "plugin.register" => agent_ops::plugin_register(bridge, session, &args),
        "agent.ops" => agent_ops::agent_ops(bridge, &args),
        "agent.read" => return agent_ops::read(bridge, session, &args),
        "agent.fill" => return agent_ops::fill(bridge, &args),
        "agent.submit" => return agent_ops::submit_or_steer(bridge, session, &args, true),
        "agent.keys" => return agent_ops::keys(bridge, &args),
        "agent.steer" => return agent_ops::submit_or_steer(bridge, session, &args, false),
        "driver.register" => crate::drivers::client::register(bridge, session, &args),
        "editor.call" => {
            let (bridge, session) = (bridge.clone(), session.clone());
            return Box::pin(async move {
                crate::exchange::editor_call(&bridge, &session, &args).await
            });
        }
        _ => Err(BridgeError::bad_request(format!("unknown op `{op}`"))),
    };
    now(r)
}

fn subscribe(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let key = opt_agent_arg(args)?;
    let mut st = bridge.lock();
    if let Some(k) = &key {
        let canonical = st.canonical(k);
        st.entry(&canonical, now_ms());
    }
    if let Some(s) = st.sessions.get_mut(session) {
        match key {
            // Stored as given; resolved at emit time (see `Subs`).
            Some(k) => {
                s.subs.keys.insert(k.to_string());
            }
            None => s.subs.all = true,
        }
    }
    Ok(json!({"claims": st.claims_json()}))
}

fn unsubscribe(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let key = opt_agent_arg(args)?;
    let mut st = bridge.lock();
    let canonical = key.as_ref().map(|k| st.canonical(k));
    let gone: Vec<String> = match &canonical {
        Some(c) => st
            .sessions
            .get(session)
            .map(|s| {
                s.subs
                    .keys
                    .iter()
                    .filter(|k| st.resolve(k) == *c)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    };
    if let Some(s) = st.sessions.get_mut(session) {
        if canonical.is_some() {
            for k in gone {
                s.subs.keys.remove(&k);
            }
        } else {
            s.subs.all = false;
            s.subs.keys.clear();
        }
    }
    Ok(json!({}))
}

fn draft_get(bridge: &Bridge, args: &Value) -> OpResult {
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    st.entry(&canonical, now_ms()).draft.touch(now_ms());
    st.mark_dirty();
    let mut r = text_rev(&st, &canonical);
    r["agent"] = json!(canonical);
    r["ops"] = st.ops(&canonical).to_json();
    Ok(r)
}

fn draft_put(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| BridgeError::bad_request("text must be a string"))?;
    let base = args
        .get("base")
        .and_then(Value::as_u64)
        .ok_or_else(|| BridgeError::bad_request("base must be an integer"))?;
    let force = match args.get("force") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(BridgeError::bad_request("force must be a boolean")),
    };
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    let now = now_ms();
    let res = st.entry(&canonical, now).draft.put(text, base, force, now);
    st.mark_dirty();
    if res? {
        let by = name_of(&st, session);
        st.emit_draft_changed(&canonical, by.as_deref());
    }
    Ok(text_rev(&st, &canonical))
}

fn history_list(bridge: &Bridge, args: &Value) -> OpResult {
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    let entries: Vec<Value> = st.agents[&canonical]
        .draft
        .history
        .iter()
        .map(|e| json!({"id": e.id, "text": e.text, "at": e.at, "reason": e.reason}))
        .collect();
    Ok(json!({"entries": entries}))
}

fn history_restore(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let id = args
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| BridgeError::bad_request("id must be an integer"))?;
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    let now = now_ms();
    let res = st.entry(&canonical, now).draft.restore(id, now);
    st.mark_dirty();
    if res? {
        let by = name_of(&st, session);
        st.emit_draft_changed(&canonical, by.as_deref());
    }
    Ok(text_rev(&st, &canonical))
}

fn editor_claim(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    let prev = st.claims.insert(canonical.clone(), session.to_owned());
    blog!(
        Level::Info,
        "editor.claim",
        agent = &canonical,
        by = name_of(&st, session).unwrap_or_default(),
        previous = prev
            .as_ref()
            .and_then(|p| name_of(&st, p))
            .unwrap_or_else(|| "-".into())
    );
    if let Some(prev) = prev.filter(|p| p != session) {
        if let Some(s) = st.sessions.get(&prev) {
            s.send(Outgoing::evt("editor.released", &canonical, json!({})));
        }
    }
    Ok(json!({"claims": st.claims_json()}))
}

fn editor_release(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    let held = st.claims.get(&canonical).is_some_and(|s| s == session);
    if held {
        st.claims.remove(&canonical);
    }
    blog!(
        Level::Info,
        "editor.release",
        agent = &canonical,
        by = name_of(&st, session).unwrap_or_default(),
        held = held
    );
    Ok(json!({"released": held}))
}
