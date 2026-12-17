//! Shared bridge state: agents, aliases, sessions, plugins, claims.
//!
//! One `std::sync::Mutex<State>` (design.md), never held across `.await`.
//! Sending on a session's unbounded outbox is not I/O, so events are queued
//! while the lock is held.

use crate::agent_ops::KeyItem;
use crate::blog;
use crate::config::Config;
use crate::drafts::{merge, Draft};
use crate::drivers::{ClientDriver, DriverRoute, PressKey};
use crate::exchange::{self, Lane};
use crate::keys::AgentKey;
use crate::log::{digest, Level};
use crate::proto::{Adapter, AgentOp, BridgeError, ErrorCode, OpResult, OpsMap, Outgoing};
use crate::session::{Session, SessionId};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};

#[derive(Debug, Clone)]
pub struct AgentEntry {
    pub draft: Draft,
    /// The agent has called the editor command at least once (used by `editor-path`).
    pub editor_seen: bool,
    /// The draft revision at which the prompt box was last known to be at
    /// least as new as the draft (SPEC.md 10.3 case 3). `None` means never
    /// (and after a restart); it counts as revision 0.
    pub box_rev: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct PluginReg {
    pub session: SessionId,
    pub ops: HashSet<AgentOp>,
}

#[derive(Debug)]
pub struct State {
    /// Canonical key -> entry.
    pub agents: HashMap<String, AgentEntry>,
    /// `session:` key -> host key it is linked to.
    pub aliases: HashMap<String, String>,
    pub sessions: HashMap<SessionId, Session>,
    /// Canonical key -> its (single, newest) plugin.
    pub plugins: HashMap<String, PluginReg>,
    /// Canonical key -> claimant session.
    pub claims: HashMap<String, SessionId>,
    /// Client driver registrations (one per session at most).
    pub drivers: Vec<ClientDriver>,
    /// Canonical key -> editor round-trip lane (see `exchange`).
    pub lanes: HashMap<String, Lane>,
    /// Generation counter for lane jobs.
    pub next_gen: u64,
    /// Canonical key -> when its last round trip expired (log only).
    pub expired_at: HashMap<String, Instant>,
    next_session: u64,
    next_driver_seq: u64,
    persist: Arc<Notify>,
}

impl State {
    pub fn new(agents: HashMap<String, AgentEntry>, persist: Arc<Notify>) -> Self {
        State {
            agents,
            aliases: HashMap::new(),
            sessions: HashMap::new(),
            plugins: HashMap::new(),
            claims: HashMap::new(),
            drivers: Vec::new(),
            lanes: HashMap::new(),
            next_gen: 0,
            expired_at: HashMap::new(),
            next_session: 0,
            next_driver_seq: 0,
            persist,
        }
    }

    /// Tell the persistence task that drafts changed (including `touched`).
    pub fn mark_dirty(&self) {
        self.persist.notify_one();
    }

    /// `s<pid>-<n>`: the pid keeps ids unique across bridge restarts, so logs
    /// of two lifetimes can be told apart (SPEC.md 8.2).
    pub fn next_session_id(&mut self) -> SessionId {
        self.next_session += 1;
        format!("s{}-{}", std::process::id(), self.next_session)
    }

    pub fn next_driver_seq(&mut self) -> u64 {
        self.next_driver_seq += 1;
        self.next_driver_seq
    }

    /// Who presses keys for `canonical` (SPEC.md 11): the newest matching
    /// client driver, else the built-in herdr-app driver for `app:` keys.
    pub fn driver_for(&self, canonical: &str) -> Option<DriverRoute> {
        let client = self
            .drivers
            .iter()
            .filter(|d| d.keys.iter().any(|k| self.resolve(k) == canonical))
            .max_by_key(|d| d.seq);
        if let Some(d) = client {
            return Some(DriverRoute::Client(d.session.clone()));
        }
        match AgentKey::parse(canonical) {
            Ok(AgentKey::Host { host, id, scope }) if host == "app" => {
                Some(DriverRoute::HerdrApp { id, scope })
            }
            _ => None,
        }
    }

    pub fn reachable(&self, canonical: &str) -> bool {
        self.driver_for(canonical).is_some()
    }

    /// Resolve a normalised key string through the alias map.
    pub fn resolve(&self, key: &str) -> String {
        self.aliases
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    pub fn canonical(&self, key: &AgentKey) -> String {
        self.resolve(&key.to_string())
    }

    /// The agent's entry, created on first use (SPEC.md 5.3). Does not touch.
    pub fn entry(&mut self, canonical: &str, now: u64) -> &mut AgentEntry {
        self.agents
            .entry(canonical.to_owned())
            .or_insert_with(|| AgentEntry {
                draft: Draft::new(now),
                editor_seen: false,
                box_rev: None,
            })
    }

    /// Record that the prompt box is now at least as new as the draft.
    pub fn mark_synced(&mut self, canonical: &str, now: u64) {
        let e = self.entry(canonical, now);
        e.box_rev = Some(e.draft.rev);
    }

    /// The `ops` map for an agent (SPEC.md 9.1/9.2). Plugin first; then the
    /// editor path for read/fill/submit once the agent has been seen using
    /// the editor command and a driver can reach it. Steer is plugin-only.
    pub fn ops(&self, canonical: &str) -> OpsMap {
        let mut m = OpsMap::default();
        if let Some(p) = self.plugins.get(canonical) {
            for op in AgentOp::ALL {
                if p.ops.contains(&op) {
                    m.set(op, Some(Adapter::Plugin));
                }
            }
        }
        if self.agents.get(canonical).is_some_and(|e| e.editor_seen) && self.reachable(canonical) {
            for op in [AgentOp::Read, AgentOp::Fill, AgentOp::Submit] {
                if m.get(op).is_none() {
                    m.set(op, Some(Adapter::Editor));
                }
            }
        }
        m
    }

    /// Link `session_key` to `host` (SPEC.md 5.3, 6.5). A `session:` entry is
    /// merged into the host's (draft, history, "editor seen") and removed;
    /// claims held under the session key move to the host unless it already
    /// has a claimant. A key already aliased to another host is re-pointed.
    /// Does not emit; the caller emits `draft.changed` for the host.
    pub fn link(&mut self, session_key: &str, host: &str, now: u64) {
        self.aliases.insert(session_key.to_owned(), host.to_owned());
        if let Some(a) = self.agents.remove(session_key) {
            let b = self.agents.remove(host);
            let editor_seen = a.editor_seen || b.as_ref().is_some_and(|b| b.editor_seen);
            let draft = merge(a.draft, b.map(|b| b.draft), now);
            self.agents.insert(
                host.to_owned(),
                AgentEntry {
                    draft,
                    editor_seen,
                    box_rev: None,
                },
            );
        }
        if let Some(c) = self.claims.remove(session_key) {
            self.claims.entry(host.to_owned()).or_insert(c);
        }
    }

    /// Fail `session`'s pending plugin requests (read/fill/submit/steer) for
    /// any of `agents` by dropping their waiters (they see `unavailable`).
    pub fn fail_pending(&mut self, session: &str, agents: &[&str]) {
        if let Some(s) = self.sessions.get_mut(session) {
            s.pending.retain(|_, p| {
                let plugin_op = AgentOp::parse(&p.op).is_some();
                let hit = p.agent.as_deref().is_some_and(|a| agents.contains(&a));
                !(plugin_op && hit)
            });
        }
    }

    /// Queue an event to every subscriber of `canonical`.
    pub fn emit(&self, ev: &str, canonical: &str, data: Value) {
        for s in self.sessions.values() {
            if s.is_ready() && s.subscribed_to(canonical, |k| self.resolve(k)) {
                s.send(Outgoing::evt(ev, canonical, data.clone()));
            }
        }
    }

    /// Emit `draft.changed {text, rev, ops, by?}` with the agent's current draft.
    pub fn emit_draft_changed(&self, canonical: &str, by: Option<&str>) {
        let (text, rev) = match self.agents.get(canonical) {
            Some(e) => (e.draft.text.clone(), e.draft.rev),
            None => (String::new(), 0),
        };
        blog!(
            Level::Debug,
            "draft.changed",
            agent = canonical,
            rev = rev,
            by = by.unwrap_or("-"),
            text = digest(&text)
        );
        let mut data = json!({"text": text, "rev": rev, "ops": self.ops(canonical).to_json()});
        if let Some(by) = by {
            data["by"] = json!(by);
        }
        self.emit("draft.changed", canonical, data);
    }

    /// Remove a closed session: its pending daemon requests fail (their
    /// senders drop), and its claims and plugin registrations go. Agents whose
    /// plugin registration went get a `draft.changed` since their ops changed.
    /// Agent entries and aliases stay.
    pub fn close_session(&mut self, id: &str) {
        self.sessions.remove(id);
        self.claims.retain(|_, s| s != id);
        let mut affected: BTreeSet<String> = self
            .plugins
            .iter()
            .filter(|(_, p)| p.session == id)
            .map(|(k, _)| k.clone())
            .collect();
        for agent in &affected {
            self.plugins.remove(agent);
        }
        for d in self.drivers.iter().filter(|d| d.session == id) {
            affected.extend(d.keys.iter().map(|k| self.resolve(k)));
        }
        self.drivers.retain(|d| d.session != id);
        for agent in &affected {
            self.emit_draft_changed(agent, None);
        }
    }

    /// Map of canonical key -> claimant name.
    pub fn claims_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        for (agent, sid) in &self.claims {
            if let Some(s) = self.sessions.get(sid) {
                m.insert(agent.clone(), json!(s.name));
            }
        }
        Value::Object(m)
    }
}

/// Time of the last request, for the idle timer (SPEC.md 4.5).
#[derive(Debug)]
pub struct Activity(Mutex<Instant>);

impl Activity {
    pub fn new() -> Self {
        Activity(Mutex::new(Instant::now()))
    }
    /// Record a request (resets the idle timer).
    pub fn touch(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }
    pub fn last(&self) -> Instant {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for Activity {
    fn default() -> Self {
        Self::new()
    }
}

/// The shared server object.
#[derive(Debug)]
pub struct Bridge {
    pub config: Config,
    state: Mutex<State>,
    /// Notified on every draft change; drives the persistence task.
    pub persist: Arc<Notify>,
    /// Set to true to start the shutdown sequence.
    pub shutdown: watch::Sender<bool>,
    /// The auth token clients must present in `hello` (also in `bridge.json`).
    pub token: String,
    /// Idle timer input; transports call `activity.touch()` per request.
    pub activity: Activity,
    /// HTTP sessions by client id (see `http_session`).
    pub http: crate::http_session::Registry,
    /// When the server started (for the `serve.stop` uptime).
    pub started: Instant,
}

impl Bridge {
    pub fn new(config: Config, agents: HashMap<String, AgentEntry>) -> Arc<Bridge> {
        let persist = Arc::new(Notify::new());
        let (shutdown, _) = watch::channel(false);
        Arc::new(Bridge {
            config,
            state: Mutex::new(State::new(agents, persist.clone())),
            persist,
            shutdown,
            token: crate::discovery::new_token(),
            activity: Activity::new(),
            http: Default::default(),
            started: Instant::now(),
        })
    }

    /// THE session-close entry point: every transport must call this when a
    /// session ends (never `State::close_session` directly). It removes the
    /// session and confirms deliveries that were awaiting its close, then
    /// starts the jobs that become pending.
    pub fn close_session(self: &Arc<Self>, id: &str) {
        let starts = {
            let mut st = self.lock();
            if let Some(s) = st.sessions.get(id) {
                blog!(
                    Level::Info,
                    "session.close",
                    session = id,
                    transport = s.transport,
                    role = s.role.map_or("-", |r| r.as_str()),
                    name = &s.name,
                    open_ms = s.opened.elapsed().as_millis()
                );
            }
            st.close_session(id);
            exchange::confirm_session(&mut st, id)
        };
        exchange::start_all(self, starts);
    }

    /// Lock the state. Never hold the guard across `.await`.
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start the shutdown sequence. Only the first call is logged, with its
    /// reason.
    pub fn request_shutdown(&self, reason: &str) {
        let first = self
            .shutdown
            .send_if_modified(|v| !std::mem::replace(v, true));
        if first {
            blog!(Level::Info, "serve.stopping", reason = reason);
        }
    }

    /// Send a daemon-to-client request to `session` and wait for its reply
    /// (SPEC.md 8.8): a timeout, a closed session or a dropped waiter fail
    /// with `unavailable`; an error reply keeps its code.
    pub async fn call_client(&self, session: &str, op: &str, args: Value) -> OpResult {
        self.call_client_within(session, op, args, self.config.reply_timeout)
            .await
    }

    /// [`Bridge::call_client`] with its own reply timeout.
    pub async fn call_client_within(
        &self,
        session: &str,
        op: &str,
        args: Value,
        timeout: Duration,
    ) -> OpResult {
        let agent = args
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_owned();
        let started = Instant::now();
        let (id, rx) = {
            let mut st = self.lock();
            let Some(s) = st.sessions.get_mut(session) else {
                blog!(
                    Level::Info,
                    "dreq.gone",
                    op = op,
                    agent = &agent,
                    target = session
                );
                return Err(BridgeError::unavailable("client gone"));
            };
            s.start_request(op, args)
        };
        blog!(
            Level::Info,
            "dreq.sent",
            id = &id,
            op = op,
            agent = &agent,
            target = session
        );
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => {
                blog!(
                    Level::Info,
                    "dreq.answered",
                    id = &id,
                    op = op,
                    agent = &agent,
                    target = session,
                    ms = started.elapsed().as_millis(),
                    result = r.as_ref().map_or_else(|e| e.code.as_str(), |_| "ok")
                );
                r
            }
            Ok(Err(_)) => {
                blog!(
                    Level::Info,
                    "dreq.dropped",
                    id = &id,
                    op = op,
                    agent = &agent,
                    target = session,
                    ms = started.elapsed().as_millis()
                );
                Err(BridgeError::unavailable("client gone"))
            }
            Err(_) => {
                blog!(
                    Level::Info,
                    "dreq.timeout",
                    id = &id,
                    op = op,
                    agent = &agent,
                    target = session,
                    ms = started.elapsed().as_millis()
                );
                if let Some(s) = self.lock().sessions.get_mut(session) {
                    s.pending.remove(&id);
                }
                Err(BridgeError::unavailable("client timed out"))
            }
        }
    }

    /// Press `key` for `canonical` through its driver. The driver is chosen
    /// under the lock; the lock is released before the press.
    /// Returns the path used: `client`, `herdr-app` or `hc`.
    pub async fn press(&self, canonical: &str, key: PressKey) -> Result<&'static str, BridgeError> {
        let route = self.lock().driver_for(canonical);
        let Some(route) = route else {
            blog!(
                Level::Info,
                "press.no_driver",
                agent = canonical,
                key = key.as_str()
            );
            return Err(BridgeError::new(
                ErrorCode::NoDriver,
                format!("no driver reaches {canonical}"),
            ));
        };
        let via = match &route {
            DriverRoute::Client(s) => format!("client:{s}"),
            DriverRoute::HerdrApp { .. } => "herdr-app".to_owned(),
        };
        blog!(
            Level::Info,
            "press.request",
            agent = canonical,
            key = key.as_str(),
            driver = &via
        );
        let started = Instant::now();
        let r = crate::drivers::press(self, canonical, &route, key).await;
        blog!(
            Level::Info,
            "press.return",
            agent = canonical,
            key = key.as_str(),
            ms = started.elapsed().as_millis(),
            path = r.as_ref().copied().unwrap_or("-"),
            result = r.as_ref().map_or_else(|e| e.code.as_str(), |_| "ok")
        );
        r
    }

    /// Press `items` for `canonical` through its driver, `gap` apart, and log
    /// the sequence without its content (SPEC.md 4.2.1). The driver is chosen
    /// under the lock; the lock is released before the press. Returns the
    /// path used: `client`, `herdr-app`, `hc` or `mixed`.
    pub async fn press_keys(
        &self,
        canonical: &str,
        items: &[KeyItem],
        gap: Duration,
    ) -> Result<&'static str, BridgeError> {
        let started = Instant::now();
        let route = self.lock().driver_for(canonical);
        let Some(route) = route else {
            blog!(
                Level::Info,
                "agent.keys",
                agent = canonical,
                route = "-",
                items = items.len(),
                outcome = ErrorCode::NoDriver.as_str(),
                ms = 0
            );
            return Err(BridgeError::new(
                ErrorCode::NoDriver,
                format!("no driver reaches {canonical}"),
            ));
        };
        let r = crate::drivers::press_keys(self, canonical, &route, items, gap).await;
        blog!(
            Level::Info,
            "agent.keys",
            agent = canonical,
            route = match (&r, &route) {
                (Ok(path), _) => path,
                (Err(_), DriverRoute::Client(_)) => "client",
                (Err(_), DriverRoute::HerdrApp { .. }) => "herdr-app",
            },
            items = items.len(),
            outcome = r.as_ref().map_or_else(|e| e.code.as_str(), |_| "ok"),
            ms = started.elapsed().as_millis()
        );
        r
    }

    /// Route a client's reply to the waiting daemon request, if any.
    pub fn on_reply(&self, session: &str, id: &Value, result: OpResult) {
        let Some(id) = id.as_str() else { return };
        let tx = self
            .lock()
            .sessions
            .get_mut(session)
            .and_then(|s| s.pending.remove(id))
            .map(|p| p.tx);
        if let Some(tx) = tx {
            let _ = tx.send(result);
        }
    }
}

#[cfg(test)]
mod session_id_tests {
    use super::*;

    #[test]
    fn session_ids_carry_the_pid() {
        let mut st = State::new(HashMap::new(), Arc::new(Notify::new()));
        let pid = std::process::id();
        assert_eq!(st.next_session_id(), format!("s{pid}-1"));
        assert_eq!(st.next_session_id(), format!("s{pid}-2"));
    }
}
