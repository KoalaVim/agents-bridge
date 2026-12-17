//! Adapter choice and the plugin path for read/fill/submit/steer (SPEC.md 9).
//!
//! Waiting on a plugin never happens under the state lock: the adapter and
//! plugin session are decided under the lock, the lock is released, the
//! daemon request is awaited, and the result is applied under a fresh lock.

use crate::blog;
use crate::drafts::BridgeWrite;
use crate::drivers::{DriverRoute, PressKey};
use crate::exchange::{self, JobKind};
use crate::keys::AgentKey;
use crate::log::Level;
use crate::now_ms;
use crate::ops::{agent_arg, agent_entry, name_of};
use crate::proto::{Adapter, AgentOp, BridgeError, ErrorCode, OpResult};
use crate::session::SessionId;
use crate::state::{Bridge, PluginReg, State};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// Where an op goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The agent's registered plugin session.
    Plugin(SessionId),
    /// The editor path, pressing keys through this driver.
    Editor(DriverRoute),
}

/// Choose the adapter for `op` on `canonical` (SPEC.md 9.1).
///
/// This is the single extension point for adapters: the `editor-path` change
/// adds the editor adapter (step 2) and `no_driver` (step 3) here, and keeps
/// `State::ops` consistent with it.
pub fn choose(st: &State, canonical: &str, op: AgentOp) -> Result<Route, BridgeError> {
    match st.ops(canonical).get(op) {
        Some(Adapter::Plugin) => st
            .plugins
            .get(canonical)
            .map(|p| Route::Plugin(p.session.clone()))
            .ok_or_else(|| unsupported(op)),
        Some(Adapter::Editor) => st
            .driver_for(canonical)
            .map(Route::Editor)
            .ok_or_else(|| BridgeError::new(ErrorCode::NoDriver, "no driver reaches the agent")),
        None => {
            let seen = st.agents.get(canonical).is_some_and(|e| e.editor_seen);
            if op != AgentOp::Steer && seen && !st.reachable(canonical) {
                Err(BridgeError::new(
                    ErrorCode::NoDriver,
                    "no driver reaches the agent",
                ))
            } else {
                Err(unsupported(op))
            }
        }
    }
}

fn unsupported(op: AgentOp) -> BridgeError {
    BridgeError::unsupported(format!("no adapter for {}", op.as_str()))
}

fn opt_text(args: &Value) -> Result<Option<String>, BridgeError> {
    match args.get("text") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(BridgeError::bad_request("text must be a string")),
    }
}

fn text_rev(st: &State, canonical: &str) -> Value {
    let d = &st.agents[canonical].draft;
    json!({"text": d.text, "rev": d.rev})
}

/// `plugin.register {agent?, session?, ops}` (SPEC.md 8.5, 8.8).
///
/// `session` may be a full `session:<id>` key or a bare id.
pub fn plugin_register(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let agent = match args.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(_)) => {
            let k = agent_arg(args)?;
            if k.is_session() {
                return Err(BridgeError::bad_request("agent must be a host key"));
            }
            Some(k.to_string())
        }
        Some(_) => return Err(BridgeError::bad_request("agent must be a string")),
    };
    let skey = match args.get("session") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let full = if s.starts_with("session:") {
                s.clone()
            } else {
                format!("session:{s}")
            };
            Some(AgentKey::parse(&full)?.to_string())
        }
        Some(_) => return Err(BridgeError::bad_request("session must be a string")),
    };
    let ops: HashSet<AgentOp> = match args.get("ops") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .filter_map(AgentOp::parse)
            .collect(),
        _ => return Err(BridgeError::bad_request("ops must be an array")),
    };

    let mut op_names: Vec<&str> = ops.iter().map(|o| o.as_str()).collect();
    op_names.sort_unstable();
    let op_names = op_names.join(",");
    let mut st = bridge.lock();
    if !st.sessions.contains_key(session) {
        return Err(BridgeError::unavailable("session closed"));
    }
    let now = now_ms();
    let canonical = match (&agent, &skey) {
        (None, None) => return Err(BridgeError::bad_request("agent or session is required")),
        (Some(host), None) => host.clone(),
        (None, Some(sk)) => st.resolve(sk),
        (Some(host), Some(sk)) => {
            st.link(sk, host, now);
            host.clone()
        }
    };
    st.entry(&canonical, now);
    blog!(
        Level::Info,
        "plugin.register",
        session = session,
        name = name_of(&st, session).unwrap_or_default(),
        agent = &canonical,
        ops = &op_names
    );

    // Newest wins. A plugin parked under the (now aliased) session key is
    // displaced too, since the registering session takes over the host key.
    let mut displaced = Vec::new();
    if let (Some(_), Some(sk)) = (&agent, &skey) {
        displaced.extend(st.plugins.remove(sk));
    }
    displaced.extend(st.plugins.insert(
        canonical.clone(),
        PluginReg {
            session: session.to_owned(),
            ops,
        },
    ));
    for old in displaced.into_iter().filter(|p| p.session != session) {
        let mut agents = vec![canonical.as_str()];
        agents.extend(skey.as_deref());
        st.fail_pending(&old.session, &agents);
    }
    st.mark_dirty();
    st.emit_draft_changed(&canonical, None);
    Ok(json!({"agent": canonical}))
}

/// `agent.ops {agent}`.
pub fn agent_ops(bridge: &Bridge, args: &Value) -> OpResult {
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    Ok(json!({"agent": canonical, "ops": st.ops(&canonical).to_json()}))
}

/// A request's remaining work, after its synchronous part has run.
pub type OpFuture = std::pin::Pin<Box<dyn std::future::Future<Output = OpResult> + Send>>;

fn done(r: OpResult) -> OpFuture {
    Box::pin(std::future::ready(r))
}

/// `agent.read {agent}`.
///
/// Not `async`: the route is chosen and an editor-path job is enqueued
/// before this returns, so requests on one connection join the agent's lane
/// in the order they arrived (SPEC.md 10.1 FIFO). The returned future waits.
pub fn read(bridge: &Arc<Bridge>, session: &str, args: &Value) -> OpFuture {
    let pre = {
        let mut st = bridge.lock();
        agent_entry(&mut st, args).and_then(|(_, canonical)| {
            st.entry(&canonical, now_ms()).draft.touch(now_ms());
            st.mark_dirty();
            let route = choose(&st, &canonical, AgentOp::Read)?;
            Ok((canonical, route, name_of(&st, session)))
        })
    };
    let (canonical, route, by) = match pre {
        Ok(p) => p,
        Err(e) => return done(Err(e)),
    };
    let bridge = bridge.clone();
    let plugin = match route {
        Route::Plugin(p) => p,
        Route::Editor(_) => {
            let rx = exchange::enqueue(&bridge, &canonical, JobKind::Read { by });
            return Box::pin(async move {
                exchange::wait(rx).await?;
                let st = bridge.lock();
                Ok(text_rev(&st, &canonical))
            });
        }
    };
    let session = session.to_owned();
    Box::pin(async move {
        let reply = bridge
            .call_client(&plugin, "read", json!({"agent": canonical}))
            .await?;
        let text = reply
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| BridgeError::unavailable("plugin read reply has no text"))?;
        let mut st = bridge.lock();
        let now = now_ms();
        let changed = st
            .entry(&canonical, now)
            .draft
            .bridge_write(text, BridgeWrite::Replace, now);
        st.mark_synced(&canonical, now);
        st.mark_dirty();
        if changed {
            let by = name_of(&st, &session);
            st.emit_draft_changed(&canonical, by.as_deref());
        }
        Ok(text_rev(&st, &canonical))
    })
}

/// The canonical key, text and route, decided under the lock.
fn prepare(
    bridge: &Bridge,
    args: &Value,
    op: AgentOp,
    reject_blank: bool,
) -> Result<(String, String, Route), BridgeError> {
    let given = opt_text(args)?;
    let mut st = bridge.lock();
    let (_, canonical) = agent_entry(&mut st, args)?;
    st.entry(&canonical, now_ms()).draft.touch(now_ms());
    st.mark_dirty();
    let route = choose(&st, &canonical, op)?;
    let text = given.unwrap_or_else(|| st.agents[&canonical].draft.text.clone());
    if reject_blank && text.trim().is_empty() {
        return Err(BridgeError::bad_request("text is blank"));
    }
    Ok((canonical, text, route))
}

/// Interpret a plugin's `{applied, reason?}` reply.
fn applied(reply: &Value) -> Result<(), BridgeError> {
    match reply.get("applied").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        Some(false) => Err(
            BridgeError::new(ErrorCode::NotApplied, "plugin did not apply")
                .with_data(json!({"reason": reply.get("reason").cloned().unwrap_or(Value::Null)})),
        ),
        None => Err(BridgeError::unavailable("plugin reply has no `applied`")),
    }
}

/// `agent.fill {agent, text?}`. Like [`read`], the editor-path job is
/// enqueued before this returns.
pub fn fill(bridge: &Arc<Bridge>, args: &Value) -> OpFuture {
    let (canonical, text, route) = match prepare(bridge, args, AgentOp::Fill, false) {
        Ok(p) => p,
        Err(e) => return done(Err(e)),
    };
    let bridge = bridge.clone();
    match route {
        Route::Editor(_) => {
            let rx = exchange::enqueue(&bridge, &canonical, JobKind::Deliver(text));
            Box::pin(async move {
                exchange::wait(rx).await?;
                Ok(json!({}))
            })
        }
        Route::Plugin(plugin) => Box::pin(async move {
            let reply = bridge
                .call_client(&plugin, "fill", json!({"agent": canonical, "text": text}))
                .await?;
            applied(&reply)?;
            bridge.lock().mark_synced(&canonical, now_ms());
            Ok(json!({}))
        }),
    }
}

/// `agent.submit` (`submit == true`) and `agent.steer {agent, text?}`. Like
/// [`read`], the editor-path delivery is enqueued before this returns.
pub fn submit_or_steer(
    bridge: &Arc<Bridge>,
    session: &str,
    args: &Value,
    submit: bool,
) -> OpFuture {
    let op = if submit {
        AgentOp::Submit
    } else {
        AgentOp::Steer
    };
    let (canonical, text, route) = match prepare(bridge, args, op, true) {
        Ok(p) => p,
        Err(e) => return done(Err(e)),
    };
    let delivery = match &route {
        Route::Editor(_) if !submit => return done(Err(unsupported(op))),
        Route::Editor(_) => Some(exchange::enqueue(
            bridge,
            &canonical,
            JobKind::Deliver(text.clone()),
        )),
        Route::Plugin(_) => None,
    };
    let bridge = bridge.clone();
    let session = session.to_owned();
    Box::pin(async move {
        match (route, delivery) {
            (Route::Plugin(plugin), _) => {
                let reply = bridge
                    .call_client(
                        &plugin,
                        op.as_str(),
                        json!({"agent": canonical, "text": text}),
                    )
                    .await?;
                applied(&reply)?;
            }
            (Route::Editor(_), Some(rx)) => {
                exchange::wait(rx).await?;
                tokio::time::sleep(bridge.config.enter_delay).await;
                bridge.press(&canonical, PressKey::Enter).await?;
            }
            (Route::Editor(_), None) => unreachable!("editor submit always enqueues"),
        }
        let mut st = bridge.lock();
        let now = now_ms();
        st.entry(&canonical, now)
            .draft
            .bridge_write("", BridgeWrite::Clear, now);
        st.mark_synced(&canonical, now);
        st.mark_dirty();
        let by = name_of(&st, &session);
        st.emit_draft_changed(&canonical, by.as_deref());
        Ok(text_rev(&st, &canonical))
    })
}
