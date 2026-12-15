//! The program agents run as `$EDITOR` (SPEC.md 10.2, 10.4): ask the bridge
//! what to do with the prompt file, else fall back to a real editor.
//! Synchronous on purpose: no async runtime for a one-shot command.

use crate::config::{env_ms, EDITOR_CONNECT, EDITOR_WAIT};
use crate::proto::{PROTOCOL_MAJOR, PROTOCOL_MINOR};
use crate::{discovery, fallback, paths};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

enum Outcome {
    Done(i32),
    Fallback,
}

/// Run the editor command; the last of `args` is the file. Returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let Some(file) = args.last() else {
        eprintln!("usage: agents-bridge editor <file>");
        return 2;
    };
    let file = std::path::absolute(file).unwrap_or_else(|_| PathBuf::from(file));
    match ask_bridge(&file) {
        Outcome::Done(code) => code,
        Outcome::Fallback => fallback::run(&file),
    }
}

/// Agent key from the environment (SPEC.md 5.2); empty variables count as unset.
pub fn caller_key() -> Option<String> {
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    if let Some(a) = var("AGENTS_BRIDGE_AGENT") {
        return Some(a);
    }
    let scoped = |id: String, prefix: &str, sock: &str| match var(sock) {
        Some(s) => format!("{prefix}:{id}@{s}"),
        None => format!("{prefix}:{id}"),
    };
    if let Some(id) = var("HERDR_PANE_ID") {
        return Some(scoped(id, "herdr", "HERDR_SOCKET_PATH"));
    }
    var("HC_TERMINAL_ID").map(|id| scoped(id, "app", "HC_TERMINAL_SOCKET"))
}

fn ask_bridge(file: &Path) -> Outcome {
    let Some(key) = caller_key() else {
        return Outcome::Fallback;
    };
    let Ok(dir) = paths::state_dir() else {
        return Outcome::Fallback;
    };
    let Ok(disc) = discovery::read(&dir) else {
        return Outcome::Fallback;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], disc.port));
    let Ok(stream) = TcpStream::connect_timeout(&addr, EDITOR_CONNECT) else {
        return Outcome::Fallback;
    };
    let wait = env_ms("AGENTS_BRIDGE_TEST_EDITOR_WAIT_MS").unwrap_or(EDITOR_WAIT);
    let deadline = Instant::now() + wait;
    let Some(answer) = exchange(&stream, &disc.token, &key, file, deadline) else {
        return Outcome::Fallback;
    };
    act(&stream, &answer, file)
}

/// Send hello + editor.call in one write and wait for the `editor.call`
/// result; `None` means fall back.
fn exchange(
    stream: &TcpStream,
    token: &str,
    key: &str,
    file: &Path,
    deadline: Instant,
) -> Option<Value> {
    let hello = json!({"t":"req","id":1,"op":"hello","args":{
        "version":{"major":PROTOCOL_MAJOR,"minor":PROTOCOL_MINOR},
        "role":"editor-call","name":"agents-bridge-editor","token":token}});
    let call = json!({"t":"req","id":2,"op":"editor.call","args":{
        "agent":key,"file":file.to_string_lossy()}});
    let payload = format!("{hello}\n{call}\n");
    let _ = stream.set_nodelay(true);
    let mut w = stream;
    w.write_all(payload.as_bytes()).ok()?;
    w.flush().ok()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
            .ok()?;
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if v["t"] != "res" {
            continue;
        }
        match v["id"].as_u64() {
            Some(1) if v["ok"] != json!(true) => return None,
            Some(2) => {
                return if v["ok"] == json!(true) {
                    Some(v["result"].clone())
                } else {
                    None
                }
            }
            _ => {}
        }
    }
}

fn act(stream: &TcpStream, answer: &Value, file: &Path) -> Outcome {
    if let Some(text) = answer.get("write").and_then(Value::as_str) {
        // The server treats the close as "file written": fsync first.
        let res = std::fs::write(file, text.as_bytes()).and_then(|_| {
            let f = std::fs::OpenOptions::new().write(true).open(file)?;
            f.sync_all()
        });
        let _ = stream.shutdown(Shutdown::Both);
        return match res {
            Ok(()) => Outcome::Done(0),
            Err(e) => {
                eprintln!("agents-bridge: cannot write {}: {e}", file.display());
                Outcome::Done(1)
            }
        };
    }
    if answer.get("read") == Some(&json!(true)) || answer.get("opened") == Some(&json!(true)) {
        let _ = stream.shutdown(Shutdown::Both);
        return Outcome::Done(0);
    }
    let _ = stream.shutdown(Shutdown::Both);
    Outcome::Fallback
}
