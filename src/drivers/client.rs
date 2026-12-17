//! Client drivers: `driver.register` and `driver.press` (SPEC.md 8.5, 8.8).

use super::{ClientDriver, PressKey};
use crate::blog;
use crate::keys::AgentKey;
use crate::log::Level;
use crate::now_ms;
use crate::proto::{BridgeError, OpResult};
use crate::state::Bridge;
use serde_json::{json, Value};
use std::collections::BTreeSet;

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
