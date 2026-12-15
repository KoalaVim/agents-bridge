//! A small blocking JSON-lines client, used by `status`, `stop` and (later)
//! the editor command.

use crate::discovery::{self, Discovery};
use crate::proto::{PROTOCOL_MAJOR, PROTOCOL_MINOR};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

pub struct BridgeClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next_id: u64,
    /// The discovery record this client connected with.
    pub discovery: Discovery,
}

impl BridgeClient {
    /// Connect using the `bridge.json` in `dir`; every read and write is
    /// bounded by `timeout`.
    pub fn connect(dir: &Path, timeout: Duration) -> io::Result<Self> {
        let d = discovery::read(dir)?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, d.port));
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(BridgeClient {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
            next_id: 0,
            discovery: d,
        })
    }

    /// Send a request and return its `result`, skipping events and other
    /// traffic. A protocol error becomes `io::ErrorKind::Other` carrying the
    /// error object as text.
    pub fn request(&mut self, op: &str, args: Value) -> io::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let mut line = json!({"t":"req","id":id,"op":op,"args":args}).to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        loop {
            let mut buf = String::new();
            if self.reader.read_line(&mut buf)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let Ok(v) = serde_json::from_str::<Value>(&buf) else {
                continue;
            };
            if v["t"] == "res" && v["id"] == json!(id) {
                return if v["ok"] == json!(true) {
                    Ok(v["result"].clone())
                } else {
                    Err(io::Error::other(v["error"].to_string()))
                };
            }
        }
    }

    /// `hello` with the discovered token.
    pub fn hello(&mut self, role: &str, name: &str) -> io::Result<Value> {
        let token = self.discovery.token.clone();
        self.request(
            "hello",
            json!({
                "version": {"major": PROTOCOL_MAJOR, "minor": PROTOCOL_MINOR},
                "role": role,
                "name": name,
                "token": token,
            }),
        )
    }

    /// Connect and say hello in one step.
    pub fn connect_hello(
        dir: &Path,
        role: &str,
        name: &str,
        timeout: Duration,
    ) -> io::Result<Self> {
        let mut c = Self::connect(dir, timeout)?;
        c.hello(role, name)?;
        Ok(c)
    }
}
