//! Shared integration-test harness: a real `agents-bridge serve` process in a
//! temp state dir, and a JSON-lines `Client` with ergonomic helpers.
//!
//! Every `Server` owns its own temp dir and kills the process on drop.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

/// Default wait for anything that should happen "soon".
pub const WAIT: Duration = Duration::from_secs(5);

pub fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agents-bridge")
}

/// Run `agents-bridge <args>` against `dir` and wait for it (blocking).
pub fn cli_in(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(bin());
    c.args(args)
        .env("AGENTS_BRIDGE_DIR", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().expect("run agents-bridge")
}

/// A child process killed (and reaped) on drop.
pub struct KillOnDrop(pub Child);

impl KillOnDrop {
    pub fn pid(&self) -> u32 {
        self.0.id()
    }
    /// Wait up to `timeout` for exit.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let end = Instant::now() + timeout;
        loop {
            if let Some(s) = self.0.try_wait().expect("try_wait") {
                return Some(s);
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Spawn `agents-bridge serve` with the given state dir and extra env.
///
/// Hermetic by default: `PATH` points at an empty dir and the herdr-app
/// bundle lookup at an empty root, so the built-in driver can never reach a
/// real `herdr-app`/`hc` on the developer's machine. Tests that exercise the
/// built-in driver pass their own `PATH` (a dir of stub scripts) in `env`.
pub fn spawn_serve(dir: &Path, env: &[(&str, &str)]) -> KillOnDrop {
    let empty = dir.with_file_name("hermetic-empty");
    std::fs::create_dir_all(&empty).expect("create hermetic dir");
    let mut c = Command::new(bin());
    c.arg("serve")
        .env("AGENTS_BRIDGE_DIR", dir)
        .env("PATH", &empty)
        .env("AGENTS_BRIDGE_TEST_BUNDLE_ROOT", &empty)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    KillOnDrop(c.spawn().expect("spawn serve"))
}

/// Contents of `bridge.json`.
#[derive(Debug, Clone)]
pub struct Disc {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub raw: Value,
}

pub fn read_disc(dir: &Path) -> Option<Disc> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join("bridge.json")).ok()?).ok()?;
    Some(Disc {
        pid: v["pid"].as_u64()? as u32,
        port: v["port"].as_u64()? as u16,
        token: v["token"].as_str()?.to_owned(),
        raw: v,
    })
}

/// Poll until `bridge.json` exists (optionally with a pid other than `not_pid`).
pub fn wait_disc(dir: &Path, not_pid: Option<u32>, timeout: Duration) -> Option<Disc> {
    let end = Instant::now() + timeout;
    loop {
        if let Some(d) = read_disc(dir) {
            if Some(d.pid) != not_pid {
                return Some(d);
            }
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A running server in its own temp dir.
pub struct Server {
    /// Declared first so the process is killed before the temp dir is
    /// removed (Windows cannot delete files a live process holds open).
    pub child: KillOnDrop,
    /// Keeps the temp dir alive.
    pub tmp: tempfile::TempDir,
    /// The state dir (`tmp/state`, created by the server, so its modes are ours).
    pub dir: PathBuf,
    pub disc: Disc,
}

impl Server {
    pub fn start() -> Server {
        Self::start_with(&[])
    }

    /// Start with extra env, e.g. `("AGENTS_BRIDGE_TEST_IDLE_MS", "300")`.
    pub fn start_with(env: &[(&str, &str)]) -> Server {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("state");
        Self::start_in(tmp, dir, env)
    }

    pub fn start_in(tmp: tempfile::TempDir, dir: PathBuf, env: &[(&str, &str)]) -> Server {
        let child = spawn_serve(&dir, env);
        let disc = wait_disc(&dir, None, WAIT).expect("server wrote bridge.json");
        assert_eq!(disc.pid, child.pid());
        Server {
            tmp,
            dir,
            child,
            disc,
        }
    }

    /// Stop this server with the CLI and start a new one in the same state
    /// dir (new port and token).
    pub fn restart(self) -> Server {
        let out = self.cli(&["stop"]);
        assert!(out.status.success(), "stop failed: {out:?}");
        let Server {
            tmp,
            dir,
            mut child,
            ..
        } = self;
        child.wait_exit(WAIT).expect("server exited after stop");
        Server::start_in(tmp, dir, &[])
    }

    pub fn pid(&self) -> u32 {
        self.child.pid()
    }
    pub fn port(&self) -> u16 {
        self.disc.port
    }
    pub fn token(&self) -> &str {
        &self.disc.token
    }

    /// Connect without saying hello.
    pub async fn connect(&self) -> Client {
        Client::connect(self.port()).await
    }

    /// Connect and complete `hello` (role/name as given).
    pub async fn client(&self, role: &str, name: &str) -> Client {
        let mut c = self.connect().await;
        c.hello(self.token(), role, name).await;
        c
    }

    /// `hello` args with this server's token.
    pub fn hello_args(&self, role: &str, name: &str) -> Value {
        hello_args(self.token(), role, name)
    }

    /// A `plugin`-role client registered for `agent` with `ops`.
    pub async fn plugin(&self, name: &str, agent: &str, ops: &[&str]) -> Client {
        let mut c = self.client("plugin", name).await;
        c.ok("plugin.register", json!({"agent": agent, "ops": ops}))
            .await;
        c
    }

    /// Run the CLI against this server's state dir.
    pub fn cli(&self, args: &[&str]) -> Output {
        cli_in(&self.dir, args, &[])
    }

    /// Wait for the server process to exit.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        self.child.wait_exit(timeout)
    }

    #[cfg(unix)]
    pub fn signal(&self, sig: i32) {
        // SAFETY: plain kill(2) on our own child.
        unsafe {
            libc::kill(self.pid() as i32, sig);
        }
    }
}

pub fn hello_args(token: &str, role: &str, name: &str) -> Value {
    json!({"version": {"major": 1, "minor": 0}, "role": role, "name": name, "token": token})
}

/// `res.ok == true` -> its `result`; panics otherwise.
pub fn result(res: &Value) -> &Value {
    assert_eq!(res["ok"], json!(true), "expected ok result, got {res}");
    &res["result"]
}

/// `res.ok == false` -> its error code; panics otherwise.
pub fn err_code(res: &Value) -> &str {
    assert_eq!(res["ok"], json!(false), "expected error, got {res}");
    res["error"]["code"].as_str().expect("error code")
}

/// A JSON-lines client. Messages that arrive while waiting for something
/// else are buffered and returned by later calls.
pub struct Client {
    rd: OwnedReadHalf,
    wr: OwnedWriteHalf,
    linebuf: Vec<u8>,
    queue: VecDeque<Value>,
    next_id: u64,
    eof: bool,
    pub timeout: Duration,
}

impl Client {
    pub async fn connect(port: u16) -> Client {
        let s = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        let (rd, wr) = s.into_split();
        Client {
            rd,
            wr,
            linebuf: Vec::new(),
            queue: VecDeque::new(),
            next_id: 0,
            eof: false,
            timeout: WAIT,
        }
    }

    /// Write raw bytes (no newline added).
    pub async fn send_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.wr.write_all(bytes).await?;
        self.wr.flush().await
    }

    /// Send one JSON message as a line.
    pub async fn send(&mut self, msg: Value) {
        let mut s = msg.to_string();
        s.push('\n');
        self.send_raw(s.as_bytes()).await.expect("send");
    }

    /// Send a request and return its id without waiting for the reply.
    pub async fn send_req(&mut self, op: &str, args: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"t":"req","id":id,"op":op,"args":args}))
            .await;
        id
    }

    /// Wait for the `res` with this id (other messages stay buffered).
    pub async fn res(&mut self, id: u64) -> Value {
        let id = json!(id);
        self.next_where(|m| m["t"] == "res" && m["id"] == id)
            .await
            .unwrap_or_else(|| panic!("no reply for id {id}"))
    }

    /// Send a request and wait for its full `res` message.
    pub async fn req(&mut self, op: &str, args: Value) -> Value {
        let id = self.send_req(op, args).await;
        self.res(id).await
    }

    /// `req`, asserting success and returning the `result`.
    pub async fn ok(&mut self, op: &str, args: Value) -> Value {
        let r = self.req(op, args).await;
        result(&r).clone()
    }

    /// `hello` with the given token; asserts success.
    pub async fn hello(&mut self, token: &str, role: &str, name: &str) -> Value {
        let r = self.req("hello", hello_args(token, role, name)).await;
        result(&r).clone()
    }

    /// Next message matching `pred` (buffered first), or `None` on timeout/EOF.
    pub async fn next_where(&mut self, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        if let Some(i) = self.queue.iter().position(&pred) {
            return self.queue.remove(i);
        }
        let end = tokio::time::Instant::now() + self.timeout;
        loop {
            let m = self.read_msg_until(end).await?;
            if pred(&m) {
                return Some(m);
            }
            self.queue.push_back(m);
        }
    }

    /// Next event named `ev`; panics on timeout.
    pub async fn next_event(&mut self, ev: &str) -> Value {
        self.next_where(|m| m["t"] == "evt" && m["ev"] == ev)
            .await
            .unwrap_or_else(|| panic!("no `{ev}` event"))
    }

    /// Next daemon-to-client request for `op`; panics on timeout.
    pub async fn next_request(&mut self, op: &str) -> Value {
        self.next_where(|m| m["t"] == "req" && m["op"] == op)
            .await
            .unwrap_or_else(|| panic!("no `{op}` request"))
    }

    /// Reply `ok` to a daemon request (`req` is the message from `next_request`).
    pub async fn reply(&mut self, req: &Value, result: Value) {
        self.send(json!({"t":"res","id":req["id"],"ok":true,"result":result}))
            .await;
    }

    /// Reply with an error code to a daemon request.
    pub async fn reply_err(&mut self, req: &Value, code: &str) {
        self.send(json!({"t":"res","id":req["id"],"ok":false,
            "error":{"code":code,"message":code}}))
            .await;
    }

    /// Assert that no event named `ev` shows up (buffered or new) within `d`.
    pub async fn expect_no_event(&mut self, ev: &str, d: Duration) {
        let old = std::mem::replace(&mut self.timeout, d);
        let m = self.next_where(|m| m["t"] == "evt" && m["ev"] == ev).await;
        self.timeout = old;
        assert!(m.is_none(), "unexpected `{ev}` event: {m:?}");
    }

    /// Assert that nothing arrives within `d`.
    pub async fn expect_silence(&mut self, d: Duration) {
        let end = tokio::time::Instant::now() + d;
        if let Some(m) = self.read_msg_until(end).await {
            panic!("unexpected message {m}");
        }
    }

    /// Assert the server closes the connection (EOF or reset) within the
    /// timeout. Returns messages received before the close.
    pub async fn expect_closed(&mut self) -> Vec<Value> {
        let end = tokio::time::Instant::now() + self.timeout;
        let mut got: Vec<Value> = self.queue.drain(..).collect();
        loop {
            match self.read_msg_until(end).await {
                Some(m) => got.push(m),
                None => {
                    assert!(self.eof, "connection still open after {:?}", self.timeout);
                    return got;
                }
            }
        }
    }

    /// Read one message, or `None` at `end` / on EOF (sets `eof`).
    async fn read_msg_until(&mut self, end: tokio::time::Instant) -> Option<Value> {
        loop {
            if let Some(pos) = self.linebuf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.linebuf.drain(..=pos).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return Some(serde_json::from_slice(&line).expect("server sent invalid JSON"));
            }
            if self.eof {
                return None;
            }
            let mut chunk = [0u8; 8192];
            match tokio::time::timeout_at(end, self.rd.read(&mut chunk)).await {
                Err(_) => return None,
                Ok(Ok(0)) | Ok(Err(_)) => {
                    self.eof = true;
                    return None;
                }
                Ok(Ok(n)) => self.linebuf.extend_from_slice(&chunk[..n]),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP helpers (hand-written client over a TCP stream).
// ---------------------------------------------------------------------------

/// A fully read HTTP response.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// First header named `name` (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        header_of(&self.headers, name)
    }

    /// The body parsed as JSON; panics otherwise.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("body is not JSON ({e}): {:?}", self.text()))
    }

    /// The body as lossy UTF-8.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn header_of<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Errors that mean "the peer is gone" rather than a malfunction.
pub fn is_closed_err(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof
    )
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Parse a response head (without the blank line): status and headers.
fn parse_head(head: &[u8]) -> (u16, Vec<(String, String)>) {
    let head = String::from_utf8_lossy(head);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status = status_line
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("bad status line {status_line:?}"));
    let headers = lines
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (k, v) = l
                .split_once(':')
                .unwrap_or_else(|| panic!("bad header {l:?}"));
            (k.trim().to_owned(), v.trim().to_owned())
        })
        .collect();
    (status, headers)
}

/// Decode a complete chunked body.
fn decode_chunked(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let eol = find_sub(raw, b"\r\n").expect("chunk size line");
        let size = usize::from_str_radix(
            std::str::from_utf8(&raw[..eol])
                .expect("chunk size utf8")
                .split(';')
                .next()
                .unwrap()
                .trim(),
            16,
        )
        .expect("chunk size");
        raw = &raw[eol + 2..];
        if size == 0 {
            return out;
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
}

/// Send `request` verbatim to `port` and read the whole response. Requests
/// should carry `Connection: close` so EOF ends the read.
pub async fn http_raw(port: u16, request: &[u8]) -> HttpResponse {
    let mut s = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    s.write_all(request).await.expect("write request");
    let mut raw = Vec::new();
    let end = tokio::time::Instant::now() + WAIT;
    loop {
        let mut chunk = [0u8; 8192];
        match tokio::time::timeout_at(end, s.read(&mut chunk))
            .await
            .expect("response timed out")
        {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            // A server that drops the socket right after replying may show
            // up as a reset (notably on Windows): that is the end of the
            // response, not a failure, as long as we got a head.
            Err(e) if is_closed_err(&e) && find_sub(&raw, b"\r\n\r\n").is_some() => break,
            Err(e) => panic!("read response: {e}"),
        }
    }
    let split = find_sub(&raw, b"\r\n\r\n").expect("response head");
    let (status, headers) = parse_head(&raw[..split]);
    let rest = &raw[split + 4..];
    let chunked = header_of(&headers, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        decode_chunked(rest)
    } else if let Some(n) = header_of(&headers, "content-length") {
        let n: usize = n.parse().expect("content-length");
        rest[..n.min(rest.len())].to_vec()
    } else {
        rest.to_vec()
    };
    HttpResponse {
        status,
        headers,
        body,
    }
}

fn build_request(
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Vec<u8> {
    let mut r = format!("{method} {path} HTTP/1.1\r\n").into_bytes();
    for (k, v) in headers {
        r.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    if let Some(b) = body {
        r.extend_from_slice(format!("Content-Length: {}\r\n", b.len()).as_bytes());
    }
    r.extend_from_slice(b"Connection: close\r\n\r\n");
    if let Some(b) = body {
        r.extend_from_slice(b);
    }
    r
}

/// Start an in-process server (no child process) in `tmp/state`, so tests can
/// inspect `running.bridge`. The herdr-app bundle root is an empty dir, so
/// the built-in driver never finds a real install.
pub async fn start_in_process(tmp: &Path) -> agents_bridge::server::Running {
    let empty = tmp.join("bundle-empty");
    std::fs::create_dir_all(&empty).expect("create bundle dir");
    let mut config = agents_bridge::config::Config::with_dir(tmp.join("state"));
    config.bundle_root = Some(empty);
    agents_bridge::server::start(config)
        .await
        .expect("start server")
        .expect("lock is free")
}

impl Server {
    fn auth_headers(&self) -> [(String, String); 2] {
        [
            ("Host".to_owned(), format!("127.0.0.1:{}", self.port())),
            (
                "Authorization".to_owned(),
                format!("Bearer {}", self.token()),
            ),
        ]
    }

    /// A request with a valid `Host` and `Authorization`.
    pub async fn http(
        &self,
        method: &str,
        path_and_query: &str,
        body: Option<&[u8]>,
    ) -> HttpResponse {
        let h = self.auth_headers();
        let hs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        self.http_with(method, path_and_query, &hs, body).await
    }

    /// A request carrying only `headers` (plus `Content-Length` and
    /// `Connection: close`), so tests can omit or forge `Host`,
    /// `Authorization` and `Origin`.
    pub async fn http_with(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> HttpResponse {
        http_raw(self.port(), &build_request(method, path, headers, body)).await
    }

    /// Open `GET /v1/stream?client=<id>` with valid credentials.
    pub async fn stream(&self, client: &str) -> HttpStream {
        let h = self.auth_headers();
        let hs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let path = format!("/v1/stream?client={client}");
        HttpStream::open(self.port(), &build_request("GET", &path, &hs, None)).await
    }

    /// `POST /v1/rpc?client=<id>` with `msg` as the JSON body.
    pub async fn rpc(&self, client: &str, msg: Value) -> HttpResponse {
        let path = format!("/v1/rpc?client={client}");
        self.http("POST", &path, Some(msg.to_string().as_bytes()))
            .await
    }
}

/// An open `GET /v1/stream`: the response head, then NDJSON messages decoded
/// incrementally from the chunked body. Mirrors [`Client`].
pub struct HttpStream {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    rd: OwnedReadHalf,
    _wr: OwnedWriteHalf,
    /// Undecoded bytes after the head.
    raw: Vec<u8>,
    /// Decoded body bytes not yet split into lines.
    linebuf: Vec<u8>,
    queue: VecDeque<Value>,
    /// Bytes left in the current chunk.
    remaining: usize,
    /// CRLF bytes still to skip after a chunk.
    crlf: usize,
    /// Body framing is chunked (else: raw bytes until EOF).
    chunked: bool,
    /// The terminating 0-chunk was seen.
    ended: bool,
    eof: bool,
    pub timeout: Duration,
}

impl HttpStream {
    /// Send `request` and read the response head.
    pub async fn open(port: u16, request: &[u8]) -> HttpStream {
        let s = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        let (mut rd, mut wr) = s.into_split();
        wr.write_all(request).await.expect("write request");
        let mut raw = Vec::new();
        let split = loop {
            if let Some(i) = find_sub(&raw, b"\r\n\r\n") {
                break i;
            }
            let mut chunk = [0u8; 4096];
            let n = tokio::time::timeout(WAIT, rd.read(&mut chunk))
                .await
                .expect("response head timed out")
                .expect("read head");
            assert!(n > 0, "EOF before response head");
            raw.extend_from_slice(&chunk[..n]);
        };
        let (status, headers) = parse_head(&raw[..split]);
        let rest = raw[split + 4..].to_vec();
        let chunked = header_of(&headers, "transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let mut st = HttpStream {
            status,
            headers,
            rd,
            _wr: wr,
            raw: rest,
            linebuf: Vec::new(),
            queue: VecDeque::new(),
            remaining: 0,
            crlf: 0,
            chunked,
            ended: false,
            eof: false,
            timeout: WAIT,
        };
        st.decode();
        st
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        header_of(&self.headers, name)
    }

    /// Move decoded body bytes from `raw` into `linebuf`.
    fn decode(&mut self) {
        if !self.chunked {
            self.linebuf.append(&mut self.raw);
            return;
        }
        loop {
            if self.ended {
                return;
            }
            if self.crlf > 0 {
                let n = self.crlf.min(self.raw.len());
                self.raw.drain(..n);
                self.crlf -= n;
                if self.crlf > 0 {
                    return;
                }
            }
            if self.remaining > 0 {
                let n = self.remaining.min(self.raw.len());
                self.linebuf.extend(self.raw.drain(..n));
                self.remaining -= n;
                if self.remaining > 0 {
                    return;
                }
                self.crlf = 2;
                continue;
            }
            let Some(eol) = find_sub(&self.raw, b"\r\n") else {
                return;
            };
            let line = String::from_utf8_lossy(&self.raw[..eol]).into_owned();
            let size = usize::from_str_radix(line.split(';').next().unwrap().trim(), 16)
                .unwrap_or_else(|_| panic!("bad chunk size {line:?}"));
            self.raw.drain(..eol + 2);
            if size == 0 {
                self.ended = true;
                return;
            }
            self.remaining = size;
        }
    }

    /// Read one NDJSON message, or `None` at `end`, at the end of the body
    /// or on EOF.
    async fn read_msg_until(&mut self, end: tokio::time::Instant) -> Option<Value> {
        loop {
            if let Some(pos) = self.linebuf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.linebuf.drain(..=pos).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return Some(serde_json::from_slice(&line).expect("server sent invalid JSON"));
            }
            if self.ended || self.eof {
                return None;
            }
            let mut chunk = [0u8; 8192];
            match tokio::time::timeout_at(end, self.rd.read(&mut chunk)).await {
                Err(_) => return None,
                Ok(Ok(0)) | Ok(Err(_)) => {
                    self.eof = true;
                    return None;
                }
                Ok(Ok(n)) => {
                    self.raw.extend_from_slice(&chunk[..n]);
                    self.decode();
                }
            }
        }
    }

    /// Next message matching `pred` (buffered first), or `None` on
    /// timeout/end of stream.
    pub async fn next_where(&mut self, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        if let Some(i) = self.queue.iter().position(&pred) {
            return self.queue.remove(i);
        }
        let end = tokio::time::Instant::now() + self.timeout;
        loop {
            let m = self.read_msg_until(end).await?;
            if pred(&m) {
                return Some(m);
            }
            self.queue.push_back(m);
        }
    }

    /// Next event named `ev`; panics on timeout.
    pub async fn next_event(&mut self, ev: &str) -> Value {
        self.next_where(|m| m["t"] == "evt" && m["ev"] == ev)
            .await
            .unwrap_or_else(|| panic!("no `{ev}` event"))
    }

    /// Next daemon-to-client request for `op`; panics on timeout.
    pub async fn next_request(&mut self, op: &str) -> Value {
        self.next_where(|m| m["t"] == "req" && m["op"] == op)
            .await
            .unwrap_or_else(|| panic!("no `{op}` request"))
    }

    /// Assert that nothing arrives within `d`.
    pub async fn expect_silence(&mut self, d: Duration) {
        if let Some(m) = self.queue.pop_front() {
            panic!("unexpected message {m}");
        }
        let end = tokio::time::Instant::now() + d;
        if let Some(m) = self.read_msg_until(end).await {
            panic!("unexpected message {m}");
        }
        assert!(!self.ended && !self.eof, "stream ended during silence");
    }

    /// Wait for the end of the stream (terminating 0-chunk or EOF). Returns
    /// the messages received before it; panics on timeout.
    pub async fn expect_ended(&mut self, timeout: Duration) -> Vec<Value> {
        let end = tokio::time::Instant::now() + timeout;
        let mut got: Vec<Value> = self.queue.drain(..).collect();
        loop {
            match self.read_msg_until(end).await {
                Some(m) => got.push(m),
                None => {
                    assert!(
                        self.ended || self.eof,
                        "stream still open after {timeout:?}"
                    );
                    return got;
                }
            }
        }
    }
}
