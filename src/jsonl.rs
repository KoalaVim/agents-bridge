//! JSON-lines framing over a TCP stream (SPEC.md 7.2).
//!
//! Full duplex: a reader loop splits on `\n`; a writer task drains the
//! session's outbox. After `hello`, each request runs in its own task so a
//! slow op never blocks later replies.

use crate::blog;
use crate::config::MAX_LINE;
use crate::log::Level;
use crate::ops;
use crate::proto::{parse_incoming, BridgeError, Incoming, Outgoing};
use crate::session::{Session, SessionId};
use crate::state::Bridge;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// How long to wait for queued replies to be written when a connection ends.
const DRAIN: Duration = Duration::from_secs(1);

/// Serve one JSON-lines connection. `initial` holds bytes already read while
/// sniffing the first byte. Returns when the connection is closed.
pub async fn serve(bridge: Arc<Bridge>, stream: TcpStream, initial: Vec<u8>) {
    let peer = stream
        .peer_addr()
        .map_or_else(|_| "-".to_owned(), |a| a.to_string());
    let (mut rd, mut wr) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let sid: SessionId = {
        let mut st = bridge.lock();
        let id = st.next_session_id();
        st.sessions.insert(id.clone(), Session::new(id.clone(), tx));
        id
    };
    blog!(
        Level::Info,
        "session.open",
        session = &sid,
        transport = "jsonl",
        peer = &peer
    );

    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            let mut line = m.to_json().to_string();
            line.push('\n');
            if wr.write_all(line.as_bytes()).await.is_err() {
                return;
            }
        }
        let _ = wr.shutdown().await;
    });

    let mut shutdown = bridge.shutdown.subscribe();
    let mut buf = initial;
    let mut ready = false;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut scanned = 0usize;

    'conn: loop {
        // Extract complete lines.
        while let Some(pos) = buf[scanned..].iter().position(|&b| b == b'\n') {
            let end = scanned + pos;
            let line: Vec<u8> = buf.drain(..=end).take(end).collect();
            scanned = 0;
            if line.len() > MAX_LINE {
                break 'conn;
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if !handle_line(&bridge, &sid, &line, &mut ready) {
                break 'conn;
            }
        }
        scanned = buf.len();
        if buf.len() > MAX_LINE {
            break;
        }
        tokio::select! {
            r = rd.read(&mut chunk) => match r {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            },
            _ = shutdown.wait_for(|v| *v) => break,
        }
    }

    // Session close: waiters fail `unavailable`, claims and plugins go.
    bridge.close_session(&sid);
    // The outbox sender is gone now; the writer flushes what is queued, then
    // shuts the socket down.
    let _ = tokio::time::timeout(DRAIN, writer).await;
}

/// Handle one non-blank line. Returns false when the connection must close.
fn handle_line(bridge: &Arc<Bridge>, sid: &SessionId, line: &[u8], ready: &mut bool) -> bool {
    bridge.activity.touch();
    let send = |m: Outgoing| {
        if let Some(s) = bridge.lock().sessions.get(sid) {
            s.send(m);
        }
    };
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        send(Outgoing::not_json());
        return true;
    };
    match parse_incoming(value) {
        Err((id, e)) => {
            send(Outgoing::res(id, Err(e)));
            true
        }
        Ok(Incoming::Evt) => true,
        Ok(Incoming::Res { id, result }) => {
            bridge.on_reply(sid, &id, result);
            true
        }
        Ok(Incoming::Req { id, op, args }) => {
            if op == "hello" {
                // Inline: the next message may depend on it.
                return match ops::hello(bridge, sid, &args) {
                    Ok(r) => {
                        *ready = true;
                        send(Outgoing::res(id, Ok(r)));
                        true
                    }
                    Err(e) => {
                        send(Outgoing::res(id, Err(e.error)));
                        !e.close
                    }
                };
            }
            if !*ready {
                send(Outgoing::res(
                    id,
                    Err(BridgeError::bad_request("hello required first")),
                ));
                return true;
            }
            // The op's synchronous part runs here, in line order; only the
            // waiting is spawned (see `ops::dispatch`).
            let fut = ops::dispatch(bridge, sid, &op, args);
            let (bridge, sid) = (bridge.clone(), sid.clone());
            tokio::spawn(async move {
                let result = fut.await;
                let ok = result.is_ok();
                if let Some(s) = bridge.lock().sessions.get(&sid) {
                    s.send(Outgoing::res(id, result));
                }
                // Reply queued first; connections drain their outbox on shutdown.
                if op == "shutdown" && ok {
                    let by = ops::name_of(&bridge.lock(), &sid).unwrap_or_default();
                    bridge.request_shutdown(&format!("shutdown op by {by}"));
                }
            });
            true
        }
    }
}
