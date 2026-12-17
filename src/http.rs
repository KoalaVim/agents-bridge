//! HTTP/1.1 transport (SPEC.md 7.3, 7.4): access checks and routing.
//!
//! A connection whose first non-whitespace byte is an ASCII letter lands
//! here. Every request is checked in a fixed order before any session state
//! is touched: Origin (403), Host (403), Bearer token (401), route (404),
//! client id (400).

use crate::config::MAX_LINE;
use crate::http_session::{CloseOnDrop, HttpSession};
use crate::ops;
use crate::proto::{parse_incoming, BridgeError, Incoming as Msg, Outgoing, Role};
use crate::state::Bridge;
use bytes::Bytes;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{
    HeaderValue, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HOST, ORIGIN,
};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::convert::Infallible;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

/// Response body: a fixed body (`Full<Bytes>`) or a custom streaming body
/// implementing `http_body::Body<Data = Bytes, Error = Infallible>`
/// (wrap it with `BodyExt::boxed_unsync`).
pub type RespBody = UnsyncBoxBody<Bytes, Infallible>;

/// Replays `prefix` (the bytes read while sniffing), then reads `inner`.
/// Writes, flush and shutdown pass straight through.
pub struct Prefixed<T> {
    prefix: Vec<u8>,
    pos: usize,
    inner: T,
}

impl<T> Prefixed<T> {
    pub fn new(prefix: Vec<u8>, inner: T) -> Self {
        Prefixed {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Prefixed<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.pos < this.prefix.len() {
            let rest = &this.prefix[this.pos..];
            let n = rest.len().min(buf.remaining());
            buf.put_slice(&rest[..n]);
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Prefixed<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

/// A plain-text error response: one line, `text/plain; charset=utf-8`.
pub fn text(status: StatusCode, msg: &str) -> Response<RespBody> {
    let mut r = Response::new(Full::new(Bytes::from(format!("{msg}\n"))).boxed_unsync());
    *r.status_mut() = status;
    r.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

/// A JSON response with a fixed body.
pub fn json(status: StatusCode, v: &Value) -> Response<RespBody> {
    let mut r = Response::new(Full::new(Bytes::from(v.to_string())).boxed_unsync());
    *r.status_mut() = status;
    r.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    r
}

/// Serve one HTTP connection. `initial` holds the bytes already read while
/// sniffing; `port` is the listener's local port (for the Host check).
/// Returns when the connection ends or, after a graceful close, on shutdown.
pub async fn serve(bridge: Arc<Bridge>, stream: TcpStream, initial: Vec<u8>, port: u16) {
    let io = TokioIo::new(Prefixed::new(initial, stream));
    let b = bridge.clone();
    let svc = service_fn(move |req: Request<Incoming>| {
        let b = b.clone();
        async move { Ok::<_, Infallible>(handle(&b, port, req).await) }
    });
    let conn = hyper::server::conn::http1::Builder::new().serve_connection(io, svc);
    tokio::pin!(conn);
    let mut shutdown = bridge.shutdown.subscribe();
    tokio::select! {
        _ = conn.as_mut() => return,
        _ = shutdown.wait_for(|v| *v) => {}
    }
    // Finish the in-flight response (e.g. the reply to the `shutdown` op).
    conn.as_mut().graceful_shutdown();
    let _ = conn.await;
}

async fn handle(bridge: &Arc<Bridge>, port: u16, req: Request<Incoming>) -> Response<RespBody> {
    if req.headers().contains_key(ORIGIN) {
        return text(
            StatusCode::FORBIDDEN,
            "forbidden: Origin header not allowed",
        );
    }
    if !host_ok(req.headers().get(HOST), port) {
        return text(StatusCode::FORBIDDEN, "forbidden: bad Host header");
    }
    if !token_ok(req.headers().get(AUTHORIZATION), &bridge.token) {
        return text(
            StatusCode::UNAUTHORIZED,
            "unauthorized: bad or missing token",
        );
    }
    let stream = match (req.method(), req.uri().path()) {
        (&Method::GET, "/v1/stream") => true,
        (&Method::POST, "/v1/rpc") => false,
        _ => return text(StatusCode::NOT_FOUND, "not found"),
    };
    let Some(client) = client_id(req.uri().query()) else {
        return text(StatusCode::BAD_REQUEST, "bad request: invalid client id");
    };
    bridge.activity.touch();
    if stream {
        route_stream(bridge, &client, req).await
    } else {
        route_rpc(bridge, &client, req).await
    }
}

fn host_ok(host: Option<&HeaderValue>, port: u16) -> bool {
    let Some(h) = host.and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let Some((name, p)) = h.rsplit_once(':') else {
        return false;
    };
    p == port.to_string() && (name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost"))
}

fn token_ok(auth: Option<&HeaderValue>, token: &str) -> bool {
    let Some(a) = auth else {
        return false;
    };
    let want = format!("Bearer {token}");
    a.as_bytes().ct_eq(want.as_bytes()).into()
}

/// Percent-decode `%XX` and `+` (space). `None` on a bad escape or non-UTF-8.
fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = b.get(i + 1..i + 3)?;
                let v = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
                out.push(v);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// The `client` query parameter, if present and `^[A-Za-z0-9_.:-]{1,128}$`.
fn client_id(query: Option<&str>) -> Option<String> {
    let raw = query?
        .split('&')
        .find_map(|kv| kv.strip_prefix("client="))?;
    let id = decode(raw)?;
    let valid = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b':' | b'-'));
    valid.then_some(id)
}

/// `GET /v1/stream`: an NDJSON response that stays open (see `http_session`).
async fn route_stream(
    bridge: &Arc<Bridge>,
    client: &str,
    _req: Request<Incoming>,
) -> Response<RespBody> {
    let body = loop {
        let session = bridge.http.get_or_create(bridge, client);
        if let Some(b) = session.attach() {
            break b;
        }
    };
    let mut r = Response::new(body.boxed_unsync());
    r.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson; charset=utf-8"),
    );
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// How long and how much of an oversized request body is read and thrown
/// away before answering 413, so the client can read the answer instead of
/// hitting a connection reset.
const DRAIN_TIME: Duration = Duration::from_secs(2);
const DRAIN_CAP: usize = 32 * 1024 * 1024;

/// Read the request body, at most `MAX_LINE` bytes. `Err` is the response.
async fn read_body(req: Request<Incoming>) -> Result<Bytes, Response<RespBody>> {
    let too_big = || text(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
    let declared = req
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut over = declared.is_some_and(|n| n > MAX_LINE as u64);
    let mut drain_end = over.then(|| tokio::time::Instant::now() + DRAIN_TIME);
    let mut body = req.into_body();
    let mut buf = Vec::new();
    let mut total = 0usize;
    loop {
        let next = match drain_end {
            Some(end) => match tokio::time::timeout_at(end, body.frame()).await {
                Ok(f) => f,
                Err(_) => break,
            },
            None => body.frame().await,
        };
        match next {
            None => break,
            Some(Err(_)) if over => break,
            Some(Err(_)) => {
                return Err(text(
                    StatusCode::BAD_REQUEST,
                    "bad request: unreadable body",
                ))
            }
            Some(Ok(frame)) => {
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                total += data.len();
                if over {
                    if total > DRAIN_CAP {
                        break;
                    }
                } else if total > MAX_LINE {
                    over = true;
                    buf = Vec::new();
                    drain_end = Some(tokio::time::Instant::now() + DRAIN_TIME);
                } else {
                    buf.extend_from_slice(&data);
                }
            }
        }
    }
    if over {
        return Err(too_big());
    }
    Ok(Bytes::from(buf))
}

/// `POST /v1/rpc`: one message in, one JSON document out.
async fn route_rpc(
    bridge: &Arc<Bridge>,
    client: &str,
    req: Request<Incoming>,
) -> Response<RespBody> {
    let (session, _guard) = loop {
        let s = bridge.http.get_or_create(bridge, client);
        if let Some(g) = s.begin_post() {
            break (s, g);
        }
    };
    let body = match read_body(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return text(StatusCode::BAD_REQUEST, "bad request: body is not JSON");
    };
    handle_message(bridge, &session, value).await
}

fn reply(m: Outgoing) -> Response<RespBody> {
    json(StatusCode::OK, &m.to_json())
}

/// Mirrors `jsonl::handle_line`, with the reply as the response body.
async fn handle_message(
    bridge: &Arc<Bridge>,
    session: &Arc<HttpSession>,
    value: Value,
) -> Response<RespBody> {
    let sid = &session.sid;
    match parse_incoming(value) {
        Err((id, e)) => reply(Outgoing::res(id, Err(e))),
        Ok(Msg::Evt) => json(StatusCode::OK, &serde_json::json!({"ok": true})),
        Ok(Msg::Res { id, result }) => {
            bridge.on_reply(sid, &id, result);
            json(StatusCode::OK, &serde_json::json!({"ok": true}))
        }
        Ok(Msg::Req { id, op, mut args }) => {
            if op == "hello" {
                // The Bearer header already authenticated this request.
                if matches!(args.get("token"), None | Some(Value::Null)) {
                    args["token"] = Value::String(bridge.token.clone());
                }
                return match ops::hello(bridge, sid, &args) {
                    Ok(r) => {
                        session.set_ready();
                        reply(Outgoing::res(id, Ok(r)))
                    }
                    Err(e) => {
                        let resp = reply(Outgoing::res(id, Err(e.error)));
                        if e.close {
                            session.close(bridge);
                        }
                        resp
                    }
                };
            }
            if !session.is_ready() {
                return reply(Outgoing::res(
                    id,
                    Err(BridgeError::bad_request("hello required first")),
                ));
            }
            // The synchronous part runs now, in arrival order.
            let fut = ops::dispatch(bridge, sid, &op, args);
            let result = fut.await;
            let ok = result.is_ok();
            let v = Outgoing::res(id, result).to_json();
            let mut resp = json(StatusCode::OK, &v);
            if op == "editor.call" {
                let role = bridge.lock().sessions.get(sid).and_then(|s| s.role);
                if role == Some(Role::EditorCall) {
                    // Close right after the response is written, so a delivery
                    // waiting on this session does not wait for the linger.
                    *resp.body_mut() = CloseOnDrop {
                        body: Full::new(Bytes::from(v.to_string())),
                        on_drop: Some((session.clone(), bridge.clone())),
                    }
                    .boxed_unsync();
                }
            }
            if op == "shutdown" && ok {
                let by = ops::name_of(&bridge.lock(), sid).unwrap_or_default();
                bridge.request_shutdown(&format!("shutdown op by {by}"));
            }
            resp
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn prefixed_replays_prefix_then_inner() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut p = Prefixed::new(b"hello ".to_vec(), b);
        a.write_all(b"world").await.unwrap();
        drop(a);
        let mut s = String::new();
        p.read_to_string(&mut s).await.unwrap();
        assert_eq!(s, "hello world");
    }

    #[tokio::test]
    async fn prefixed_small_buffer_and_writes_pass_through() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut p = Prefixed::new(b"abcdef".to_vec(), b);
        let mut buf = [0u8; 4];
        assert_eq!(p.read(&mut buf).await.unwrap(), 4);
        assert_eq!(&buf, b"abcd");
        assert_eq!(p.read(&mut buf).await.unwrap(), 2);
        assert_eq!(&buf[..2], b"ef");
        p.write_all(b"out").await.unwrap();
        p.flush().await.unwrap();
        p.shutdown().await.unwrap();
        let mut s = String::new();
        a.read_to_string(&mut s).await.unwrap();
        assert_eq!(s, "out");
    }

    #[test]
    fn client_ids() {
        assert_eq!(
            client_id(Some("client=a.b_c:d-1")).as_deref(),
            Some("a.b_c:d-1")
        );
        assert_eq!(client_id(Some("x=1&client=abc")).as_deref(), Some("abc"));
        assert_eq!(client_id(Some("client=a%2Eb")).as_deref(), Some("a.b"));
        for bad in [
            "client=a%20b",
            "client=a+b",
            "client=a b",
            "client=",
            "x=1",
            "client=%zz",
            "client=%",
        ] {
            assert_eq!(client_id(Some(bad)), None, "{bad}");
        }
        assert_eq!(client_id(None), None);
        assert!(client_id(Some(&format!("client={}", "a".repeat(128)))).is_some());
        assert!(client_id(Some(&format!("client={}", "a".repeat(129)))).is_none());
    }

    #[test]
    fn host_checks() {
        let h = |s: &'static str| HeaderValue::from_static(s);
        assert!(host_ok(Some(&h("127.0.0.1:80")), 80));
        assert!(host_ok(Some(&h("LocalHost:80")), 80));
        assert!(!host_ok(Some(&h("127.0.0.1:81")), 80));
        assert!(!host_ok(Some(&h("127.0.0.1")), 80));
        assert!(!host_ok(Some(&h("evil.example:80")), 80));
        assert!(!host_ok(None, 80));
    }
}
