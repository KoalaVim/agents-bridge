//! Client drivers: `driver.register` and `driver.press` (SPEC.md 8.5, 8.8).

use super::{ClientDriver, PressKey};
use crate::agent_ops::KeyItem;
use crate::blog;
use crate::keys::AgentKey;
use crate::log::Level;
use crate::now_ms;
use crate::proto::{BridgeError, ErrorCode, OpResult};
use crate::state::Bridge;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::Duration;

/// Send `driver.press {agent, key}` to the driver session.
pub async fn press(
    bridge: &Bridge,
    session: &str,
    canonical: &str,
    key: PressKey,
) -> Result<(), BridgeError> {
    bridge
        .call_client(
            session,
            "driver.press",
            json!({"agent": canonical, "key": key.as_str()}),
        )
        .await
        .map(|_| ())
}

/// Send `driver.keys {agent, keys, gap_ms}` to the driver session (SPEC.md
/// 8.8). The reply may take as long as the gaps: the timeout is the usual
/// reply timeout plus one gap per item. A driver that answers `bad_request`
/// or `unsupported` (an old driver does not know the request) makes it
/// `unsupported`; other errors keep their code and data.
pub async fn press_keys(
    bridge: &Bridge,
    session: &str,
    canonical: &str,
    items: &[KeyItem],
    gap: Duration,
) -> Result<(), BridgeError> {
    let n = u32::try_from(items.len()).unwrap_or(u32::MAX);
    let timeout = bridge.config.reply_timeout + gap.saturating_mul(n);
    let keys: Vec<Value> = items.iter().map(KeyItem::to_json).collect();
    let args = json!({"agent": canonical, "keys": keys, "gap_ms": gap.as_millis() as u64});
    match bridge
        .call_client_within(session, "driver.keys", args, timeout)
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if matches!(e.code, ErrorCode::BadRequest | ErrorCode::Unsupported) => Err(
            BridgeError::unsupported("the driver does not support driver.keys"),
        ),
        Err(e) => Err(e),
    }
}

/// `driver.register {agents}`: replaces the session's set entirely.
pub fn register(bridge: &Bridge, session: &str, args: &Value) -> OpResult {
    let Some(Value::Array(list)) = args.get("agents") else {
        return Err(BridgeError::bad_request("agents must be an array"));
    };
    let mut keys = Vec::new();
    for v in list {
        let s = v
            .as_str()
            .ok_or_else(|| BridgeError::bad_request("agents must be strings"))?;
        let k = AgentKey::parse(s)?.to_string();
        if !keys.contains(&k) {
            keys.push(k);
        }
    }

    let mut st = bridge.lock();
    if !st.sessions.contains_key(session) {
        return Err(BridgeError::unavailable("session closed"));
    }
    blog!(
        Level::Info,
        "driver.register",
        session = session,
        name = crate::ops::name_of(&st, session).unwrap_or_default(),
        agents = keys.join(",")
    );
    let mut affected: BTreeSet<String> = BTreeSet::new();
    for d in st.drivers.iter().filter(|d| d.session == session) {
        affected.extend(d.keys.iter().map(|k| st.resolve(k)));
    }
    st.drivers.retain(|d| d.session != session);
    let seq = st.next_driver_seq();
    let now = now_ms();
    for k in &keys {
        let c = st.resolve(k);
        st.entry(&c, now);
        affected.insert(c);
    }
    st.drivers.push(ClientDriver {
        session: session.to_owned(),
        keys,
        seq,
    });
    st.mark_dirty();
    for agent in &affected {
        st.emit_draft_changed(agent, None);
    }
    Ok(json!({}))
}
