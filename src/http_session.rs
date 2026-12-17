//! HTTP sessions (design.md "HttpSession"): a core `Session` that outlives
//! individual requests. A pump task moves the session outbox to the current
//! `GET /v1/stream` body (or to a queue while none is attached); a lifecycle
//! task closes the session once it has been inactive for the linger time.
//!
//! Lock rules: `Inner` and the bridge `State` are never held together, and
//! neither is held across `.await`. Sessions are closed only through
//! `Bridge::close_session`.

use crate::blog;
use crate::log::Level;
use crate::session::{Session, SessionId};
use crate::state::Bridge;
use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use http_body_util::Full;
use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use tokio::sync::{mpsc, Notify};
use tokio::time::{Instant, Sleep};

/// Client id -> live HTTP session.
#[derive(Default)]
pub struct Registry(Mutex<HashMap<String, Arc<HttpSession>>>);

impl fmt::Debug for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Registry")
    }
}

impl Registry {
    /// The session for `client`, created on first use (with its pump and
    /// lifecycle tasks). Lock order: registry, then bridge state.
    pub fn get_or_create(&self, bridge: &Arc<Bridge>, client: &str) -> Arc<HttpSession> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = map.get(client) {
            return s.clone();
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let sid = {
            let mut st = bridge.lock();
            let id = st.next_session_id();
            st.sessions.insert(
                id.clone(),
                Session::new(id.clone(), tx).with_transport("http", Some(client.to_owned())),
            );
            id
        };
        blog!(
            Level::Info,
            "session.open",
            session = &sid,
            transport = "http",
            client = client
        );
        let s = Arc::new(HttpSession {
            client: client.to_owned(),
            sid,
            inner: Mutex::new(Inner {
                ready: false,
                stream: None,
                queue: VecDeque::new(),
                inflight: 0,
                deadline: Some(Instant::now() + bridge.config.http_linger),
                closed: false,
                next_gen: 0,
            }),
            wake: Notify::new(),
            linger: bridge.config.http_linger,
            lifetime: bridge.config.stream_lifetime,
        });
        map.insert(client.to_owned(), s.clone());
        drop(map);
        tokio::spawn(pump(s.clone(), rx));
        tokio::spawn(lifecycle(s.clone(), bridge.clone()));
        s
    }

    fn remove(&self, s: &Arc<HttpSession>) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if map.get(&s.client).is_some_and(|c| Arc::ptr_eq(c, s)) {
            map.remove(&s.client);
        }
    }
}

struct StreamHandle {
    gen: u64,
    tx: mpsc::UnboundedSender<Bytes>,
}

struct Inner {
    /// `hello` succeeded.
    ready: bool,
    stream: Option<StreamHandle>,
    queue: VecDeque<Bytes>,
    inflight: usize,
    /// When inactive: close the session at this time.
    deadline: Option<Instant>,
    closed: bool,
    next_gen: u64,
}

impl Inner {
    fn active(&self) -> bool {
        self.stream.is_some() || self.inflight > 0
    }
}

pub struct HttpSession {
    pub client: String,
    pub sid: SessionId,
    inner: Mutex<Inner>,
    wake: Notify,
    linger: std::time::Duration,
    lifetime: std::time::Duration,
}

impl HttpSession {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Recompute the linger deadline after a transition; wake the lifecycle task.
    fn settle(&self, g: &mut Inner) {
        g.deadline = if g.active() {
            None
        } else {
            Some(Instant::now() + self.linger)
        };
        self.wake.notify_one();
    }

    pub fn is_ready(&self) -> bool {
        self.inner().ready
    }

    /// `hello` succeeded: start delivering, flushing what was queued.
    pub fn set_ready(&self) {
        let mut g = self.inner();
        g.ready = true;
        flush(&mut g);
    }

    /// Count a POST in flight. `None` if the session has closed (the caller
    /// fetches a fresh one).
    pub fn begin_post(self: &Arc<Self>) -> Option<PostGuard> {
        let mut g = self.inner();
        if g.closed {
            return None;
        }
        g.inflight += 1;
        g.deadline = None;
        Some(PostGuard(self.clone()))
    }

    /// Attach a new stream, replacing (ending) the previous one. `None` if
    /// the session has closed.
    pub fn attach(self: &Arc<Self>) -> Option<StreamBody> {
        let lifetime = self.lifetime;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut g = self.inner();
        if g.closed {
            return None;
        }
        g.next_gen += 1;
        let gen = g.next_gen;
        // Dropping the old sender ends the old body after what it buffered.
        g.stream = Some(StreamHandle { gen, tx });
        g.deadline = None;
        flush(&mut g);
        drop(g);
        self.wake.notify_one();
        Some(StreamBody {
            rx,
            sleep: Box::pin(tokio::time::sleep(lifetime)),
            expired: false,
            session: self.clone(),
            gen,
        })
    }

    /// Close the session through the shared path.
    pub fn close(self: &Arc<Self>, bridge: &Arc<Bridge>) {
        {
            let mut g = self.inner();
            if g.closed {
                return;
            }
            g.closed = true;
            g.stream = None;
            g.queue.clear();
        }
        bridge.http.remove(self);
        bridge.close_session(&self.sid);
        self.wake.notify_one();
    }
}

/// Move queued lines into the attached stream if the session is ready.
fn flush(g: &mut Inner) {
    if !g.ready {
        return;
    }
    if let Some(s) = &g.stream {
        while let Some(line) = g.queue.pop_front() {
            if s.tx.send(line.clone()).is_err() {
                g.queue.push_front(line);
                break;
            }
        }
    }
}

/// Counts one POST in flight; dropping it ends the count.
pub struct PostGuard(Arc<HttpSession>);

impl Drop for PostGuard {
    fn drop(&mut self) {
        let mut g = self.0.inner();
        g.inflight = g.inflight.saturating_sub(1);
        self.0.settle(&mut g);
    }
}

async fn pump(s: Arc<HttpSession>, mut rx: mpsc::UnboundedReceiver<crate::proto::Outgoing>) {
    while let Some(m) = rx.recv().await {
        let mut line = m.to_json().to_string();
        line.push('\n');
        let line = Bytes::from(line);
        let mut g = s.inner();
        if g.closed {
            continue;
        }
        if g.ready {
            if let Some(st) = &g.stream {
                if st.tx.send(line.clone()).is_ok() {
                    continue;
                }
            }
        }
        g.queue.push_back(line);
    }
}

async fn lifecycle(s: Arc<HttpSession>, bridge: Arc<Bridge>) {
    let mut shutdown = bridge.shutdown.subscribe();
    loop {
        let deadline = {
            let g = s.inner();
            if g.closed {
                return;
            }
            if g.active() {
                None
            } else {
                g.deadline
            }
        };
        tokio::select! {
            // The `watch` read guard must not live into the arm: `close` reads
            // the same channel again and would deadlock behind a writer.
            _ = async { shutdown.wait_for(|v| *v).await.ok(); } => {
                s.close(&bridge);
                return;
            }
            _ = s.wake.notified() => {}
            _ = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending().await,
                }
            } => {
                let due = {
                    let g = s.inner();
                    !g.active() && g.deadline.is_some_and(|d| d <= Instant::now())
                };
                if due {
                    s.close(&bridge);
                    return;
                }
            }
        }
    }
}

/// The body of `GET /v1/stream`: NDJSON lines until the lifetime fires, the
/// stream is replaced, the session closes or the client goes away.
pub struct StreamBody {
    rx: mpsc::UnboundedReceiver<Bytes>,
    sleep: Pin<Box<Sleep>>,
    expired: bool,
    session: Arc<HttpSession>,
    gen: u64,
}

impl Body for StreamBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let this = &mut *self;
        if !this.expired && this.sleep.as_mut().poll(cx).is_ready() {
            this.expired = true;
            {
                let mut g = this.session.inner();
                if g.stream.as_ref().is_some_and(|s| s.gen == this.gen) {
                    g.stream = None;
                    this.session.settle(&mut g);
                }
            }
            // Yield what was buffered, then end.
            this.rx.close();
        }
        match this.rx.poll_recv(cx) {
            Poll::Ready(Some(b)) => Poll::Ready(Some(Ok(Frame::data(b)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for StreamBody {
    fn drop(&mut self) {
        let mut g = self.session.inner();
        if g.stream.as_ref().is_some_and(|s| s.gen == self.gen) {
            g.stream = None;
            // Lines the client never received go back to the front.
            let mut lines = Vec::new();
            while let Ok(b) = self.rx.try_recv() {
                lines.push(b);
            }
            for l in lines.into_iter().rev() {
                g.queue.push_front(l);
            }
            self.session.settle(&mut g);
        }
    }
}

/// A fixed body that closes an HTTP session when hyper drops it (fully
/// written, or the connection went away). Used for `editor-call` sessions.
pub struct CloseOnDrop {
    pub body: Full<Bytes>,
    pub on_drop: Option<(Arc<HttpSession>, Arc<Bridge>)>,
}

impl Body for CloseOnDrop {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }
    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        if let Some((s, b)) = self.on_drop.take() {
            s.close(&b);
        }
    }
}
