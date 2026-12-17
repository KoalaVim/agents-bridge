//! A client session, independent of transport (design.md "Sessions are
//! transport-independent"). The transport drains `outbox` to its socket.

use crate::proto::{OpResult, Outgoing, Role};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use tokio::sync::{mpsc, oneshot};

pub type SessionId = String;

/// A session's subscriptions (SPEC.md 8.5). Keys are stored as given
/// (normalised string form, possibly an alias) and resolved to the canonical
/// key when an event is routed, so a subscription made through a `session:`
/// key keeps working after that key is linked.
#[derive(Debug, Default, Clone)]
pub struct Subs {
    pub all: bool,
    pub keys: HashSet<String>,
}

/// A daemon-to-client request awaiting its reply. `agent` is the canonical
/// key from the request args, so a replaced plugin's requests for that agent
/// can be failed.
#[derive(Debug)]
pub struct Pending {
    pub op: String,
    pub agent: Option<String>,
    pub tx: oneshot::Sender<OpResult>,
}

#[derive(Debug)]
pub struct Session {
    pub id: SessionId,
    /// Display name for `by` and claim lists; defaults to the session id.
    pub name: String,
    /// Set once `hello` succeeds.
    pub role: Option<Role>,
    pub outbox: mpsc::UnboundedSender<Outgoing>,
    /// Daemon-to-client requests awaiting a reply, by id (`d1`, `d2`, …).
    /// Dropping a sender makes the waiter fail with `unavailable`.
    pub pending: HashMap<String, Pending>,
    next_req: u64,
    pub subs: Subs,
    /// `jsonl` or `http`, for the log.
    pub transport: &'static str,
    /// The `client` query param of an HTTP session, for the log.
    pub client: Option<String>,
    pub opened: Instant,
}

impl Session {
    pub fn new(id: SessionId, outbox: mpsc::UnboundedSender<Outgoing>) -> Self {
        Session {
            name: id.clone(),
            id,
            role: None,
            outbox,
            pending: HashMap::new(),
            next_req: 0,
            subs: Subs::default(),
            transport: "jsonl",
            client: None,
            opened: Instant::now(),
        }
    }

    pub fn with_transport(mut self, transport: &'static str, client: Option<String>) -> Self {
        self.transport = transport;
        self.client = client;
        self
    }

    /// True once `hello` succeeded.
    pub fn is_ready(&self) -> bool {
        self.role.is_some()
    }

    /// Queue a message to the client. A closed outbox is ignored: the session
    /// is being torn down.
    pub fn send(&self, msg: Outgoing) {
        let _ = self.outbox.send(msg);
    }

    /// Start a daemon-to-client request: allocate the next `dN` id, register
    /// a waiter and queue the `req`. Call under the state lock; await the
    /// receiver after releasing it.
    pub fn start_request(
        &mut self,
        op: &str,
        args: serde_json::Value,
    ) -> (String, oneshot::Receiver<OpResult>) {
        self.next_req += 1;
        let id = format!("d{}", self.next_req);
        let (tx, rx) = oneshot::channel();
        self.pending.insert(
            id.clone(),
            Pending {
                op: op.to_owned(),
                agent: args
                    .get("agent")
                    .and_then(|a| a.as_str())
                    .map(str::to_owned),
                tx,
            },
        );
        self.send(Outgoing::Req {
            id: id.clone(),
            op: op.to_owned(),
            args,
        });
        (id, rx)
    }

    /// Whether this session should receive events for `canonical`, given an
    /// alias resolver.
    pub fn subscribed_to(&self, canonical: &str, resolve: impl Fn(&str) -> String) -> bool {
        self.subs.all || self.subs.keys.iter().any(|k| resolve(k) == canonical)
    }
}
