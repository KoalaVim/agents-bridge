//! Drivers: how the bridge presses keys in an agent's terminal (SPEC.md 11).
//!
//! A client driver is a session that registered for agent keys with
//! `driver.register`; the built-in herdr-app driver reaches `app:` keys.

pub mod client;
pub mod herdr_app;

use crate::agent_ops::KeyItem;
use crate::proto::BridgeError;
use crate::session::SessionId;
use crate::state::Bridge;
use std::time::Duration;

/// A key the bridge asks a driver to press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressKey {
    /// The editor-opening key (Ctrl+G).
    Editor,
    Enter,
}

impl PressKey {
    pub fn as_str(self) -> &'static str {
        match self {
            PressKey::Editor => "editor",
            PressKey::Enter => "enter",
        }
    }
}

/// Who presses keys for an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverRoute {
    Client(SessionId),
    HerdrApp { id: String, scope: Option<String> },
}

/// A session's registration: the keys it drives and its recency.
#[derive(Debug, Clone)]
pub struct ClientDriver {
    pub session: SessionId,
    /// Normalised keys as registered; may be aliases.
    pub keys: Vec<String>,
    /// Registration order; the highest matching one wins.
    pub seq: u64,
}

/// Press `key` for `canonical` via `route`. Never call under the state lock.
pub async fn press(
    bridge: &Bridge,
    canonical: &str,
    route: &DriverRoute,
    key: PressKey,
) -> Result<&'static str, BridgeError> {
    match route {
        DriverRoute::Client(session) => client::press(bridge, session, canonical, key)
            .await
            .map(|()| "client"),
        DriverRoute::HerdrApp { id, scope } => {
            herdr_app::press(&bridge.config, id, scope.as_deref(), key).await
        }
    }
}

/// Press a sequence for `canonical` via `route`, `gap` apart. On a failed
/// item the error carries `data: {pressed}`. Never call under the state lock.
pub async fn press_keys(
    bridge: &Bridge,
    canonical: &str,
    route: &DriverRoute,
    items: &[KeyItem],
    gap: Duration,
) -> Result<&'static str, BridgeError> {
    match route {
        DriverRoute::Client(session) => client::press_keys(bridge, session, canonical, items, gap)
            .await
            .map(|()| "client"),
        DriverRoute::HerdrApp { id, scope } => {
            herdr_app::press_keys(&bridge.config, id, scope.as_deref(), items, gap).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_ops::{choose, Route};
    use crate::config::Config;
    use crate::drafts::Draft;
    use crate::proto::{AgentOp, ErrorCode};
    use crate::session::Session;
    use crate::state::{AgentEntry, State};
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::sync::Notify;

    fn state() -> State {
        State::new(HashMap::new(), Arc::new(Notify::new()))
    }

    fn reg(st: &mut State, session: &str, keys: &[&str]) {
        let seq = st.next_driver_seq();
        st.drivers.retain(|d| d.session != session);
        st.drivers.push(ClientDriver {
            session: session.into(),
            keys: keys.iter().map(|k| k.to_string()).collect(),
            seq,
        });
    }

    fn seen(st: &mut State, key: &str) {
        st.agents.insert(
            key.into(),
            AgentEntry {
                draft: Draft::new(0),
                editor_seen: true,
                box_rev: None,
            },
        );
    }

    #[test]
    fn replace_set() {
        let mut st = state();
        reg(&mut st, "s1", &["nvim:1", "nvim:2"]);
        assert!(st.driver_for("nvim:1").is_some());
        reg(&mut st, "s1", &["nvim:2"]);
        assert_eq!(st.driver_for("nvim:1"), None);
        assert_eq!(
            st.driver_for("nvim:2"),
            Some(DriverRoute::Client("s1".into()))
        );
    }

    #[test]
    fn register_by_alias() {
        let mut st = state();
        st.link("session:s1", "herdr:p1", 0);
        reg(&mut st, "d", &["session:s1"]);
        assert_eq!(
            st.driver_for("herdr:p1"),
            Some(DriverRoute::Client("d".into()))
        );
    }

    #[test]
    fn client_overrides_builtin_and_newest_wins() {
        let mut st = state();
        assert_eq!(
            st.driver_for("app:t1"),
            Some(DriverRoute::HerdrApp {
                id: "t1".into(),
                scope: None
            })
        );
        reg(&mut st, "a", &["app:t1"]);
        assert_eq!(
            st.driver_for("app:t1"),
            Some(DriverRoute::Client("a".into()))
        );
        reg(&mut st, "b", &["app:t1"]);
        assert_eq!(
            st.driver_for("app:t1"),
            Some(DriverRoute::Client("b".into()))
        );
    }

    #[test]
    fn reachability_and_scope() {
        let mut st = state();
        assert!(!st.reachable("herdr:p1"));
        assert_eq!(
            st.driver_for("app:t1@/tmp/hc.sock"),
            Some(DriverRoute::HerdrApp {
                id: "t1".into(),
                scope: Some("/tmp/hc.sock".into())
            })
        );
        reg(&mut st, "a", &["herdr:p1"]);
        assert!(st.reachable("herdr:p1"));
    }

    #[test]
    fn ops_and_choose() {
        let mut st = state();
        seen(&mut st, "nvim:1");
        // seen but unreachable
        assert_eq!(st.ops("nvim:1").to_json()["read"], serde_json::Value::Null);
        for op in [AgentOp::Read, AgentOp::Fill, AgentOp::Submit] {
            assert_eq!(
                choose(&st, "nvim:1", op).unwrap_err().code,
                ErrorCode::NoDriver
            );
        }
        assert_eq!(
            choose(&st, "nvim:1", AgentOp::Steer).unwrap_err().code,
            ErrorCode::Unsupported
        );
        reg(&mut st, "d", &["nvim:1"]);
        let j = st.ops("nvim:1").to_json();
        assert_eq!(j["read"], "editor");
        assert_eq!(j["fill"], "editor");
        assert_eq!(j["submit"], "editor");
        assert_eq!(j["steer"], serde_json::Value::Null);
        assert_eq!(
            choose(&st, "nvim:1", AgentOp::Read).unwrap(),
            Route::Editor(DriverRoute::Client("d".into()))
        );
        assert_eq!(
            choose(&st, "nvim:1", AgentOp::Steer).unwrap_err().code,
            ErrorCode::Unsupported
        );
        // not editor_seen
        st.agents.get_mut("nvim:1").unwrap().editor_seen = false;
        assert_eq!(st.ops("nvim:1").to_json()["read"], serde_json::Value::Null);
        assert_eq!(
            choose(&st, "nvim:1", AgentOp::Read).unwrap_err().code,
            ErrorCode::Unsupported
        );
    }

    #[tokio::test]
    async fn press_without_driver_is_no_driver() {
        let tmp = tempfile::tempdir().unwrap();
        let bridge = Bridge::new(Config::with_dir(tmp.path().into()), HashMap::new());
        let e = bridge.press("herdr:p1", PressKey::Enter).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::NoDriver);
    }

    #[tokio::test]
    async fn press_passes_driver_replies_through() {
        let tmp = tempfile::tempdir().unwrap();
        let bridge = Bridge::new(Config::with_dir(tmp.path().into()), HashMap::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut st = bridge.lock();
            st.sessions
                .insert("s1".into(), Session::new("s1".into(), tx));
            reg(&mut st, "s1", &["nvim:1"]);
        }
        for reply in [
            Err(crate::proto::BridgeError::new(
                ErrorCode::Unavailable,
                "nope",
            )),
            Ok(serde_json::json!({})),
        ] {
            let b = bridge.clone();
            let h = tokio::spawn(async move { b.press("nvim:1", PressKey::Editor).await });
            let Some(crate::proto::Outgoing::Req { id, op, args }) = rx.recv().await else {
                panic!("expected a request");
            };
            assert_eq!(op, "driver.press");
            assert_eq!(
                args,
                serde_json::json!({"agent": "nvim:1", "key": "editor"})
            );
            let ok = reply.is_ok();
            bridge.on_reply("s1", &serde_json::json!(id), reply);
            let r = h.await.unwrap();
            if ok {
                assert!(r.is_ok());
            } else {
                assert_eq!(r.unwrap_err().code, ErrorCode::Unavailable);
            }
        }
    }
}
