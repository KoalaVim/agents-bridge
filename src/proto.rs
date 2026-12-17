//! Wire message types and error codes (SPEC.md 8.1, 8.4).
//!
//! Transport-independent: JSON lines (and later HTTP) both carry these.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::fmt;

pub const PROTOCOL_MAJOR: u64 = 1;
pub const PROTOCOL_MINOR: u64 = 0;

/// Error codes (SPEC.md 8.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    Version,
    BadRequest,
    Conflict,
    Unsupported,
    NoDriver,
    NotApplied,
    Expired,
    Unavailable,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Unauthorized => "unauthorized",
            ErrorCode::Version => "version",
            ErrorCode::BadRequest => "bad_request",
            ErrorCode::Conflict => "conflict",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::NoDriver => "no_driver",
            ErrorCode::NotApplied => "not_applied",
            ErrorCode::Expired => "expired",
            ErrorCode::Unavailable => "unavailable",
        }
    }

    pub fn parse(s: &str) -> Option<ErrorCode> {
        serde_json::from_value(Value::String(s.to_owned())).ok()
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A protocol error: `{code, message, data?}`.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeError {
    pub code: ErrorCode,
    pub message: String,
    pub data: Option<Value>,
}

impl BridgeError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        BridgeError {
            code,
            message: message.into(),
            data: None,
        }
    }
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, message)
    }
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unavailable, message)
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unsupported, message)
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("code".into(), json!(self.code.as_str()));
        m.insert("message".into(), json!(self.message));
        if let Some(d) = &self.data {
            m.insert("data".into(), d.clone());
        }
        Value::Object(m)
    }

    /// Parse an error object from a client's reply (SPEC.md 8.8): the code is
    /// kept when it is a known code, otherwise it becomes `unavailable`.
    pub fn from_reply(v: &Value) -> Self {
        let code = v
            .get("code")
            .and_then(Value::as_str)
            .and_then(ErrorCode::parse)
            .unwrap_or(ErrorCode::Unavailable);
        let message = v
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("client error")
            .to_owned();
        BridgeError {
            code,
            message,
            data: v.get("data").cloned(),
        }
    }
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BridgeError {}

pub type OpResult = Result<Value, BridgeError>;

/// Client roles (SPEC.md 8.3). Roles only affect event routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Editor,
    Plugin,
    Driver,
    Ui,
    EditorCall,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Editor => "editor",
            Role::Plugin => "plugin",
            Role::Driver => "driver",
            Role::Ui => "ui",
            Role::EditorCall => "editor-call",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        serde_json::from_value(Value::String(s.to_owned())).ok()
    }
}

/// A message the server sends to a client. Serialized with [`Outgoing::to_json`].
#[derive(Debug, Clone, PartialEq)]
pub enum Outgoing {
    /// Daemon-to-client request; ids are `d1`, `d2`, … per session.
    Req { id: String, op: String, args: Value },
    /// Reply to a client request. `id` is the client's id (string, number or null).
    Res { id: Value, result: OpResult },
    /// Event; `agent` is always the canonical key.
    Evt {
        ev: String,
        agent: String,
        data: Value,
    },
}

impl Outgoing {
    pub fn res(id: Value, result: OpResult) -> Self {
        Outgoing::Res { id, result }
    }
    pub fn evt(ev: &str, agent: &str, data: Value) -> Self {
        Outgoing::Evt {
            ev: ev.to_owned(),
            agent: agent.to_owned(),
            data,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Outgoing::Req { id, op, args } => {
                json!({"t": "req", "id": id, "op": op, "args": args})
            }
            Outgoing::Res { id, result: Ok(r) } => {
                json!({"t": "res", "id": id, "ok": true, "result": r})
            }
            Outgoing::Res { id, result: Err(e) } => {
                json!({"t": "res", "id": id, "ok": false, "error": e.to_json()})
            }
            Outgoing::Evt { ev, agent, data } => {
                json!({"t": "evt", "ev": ev, "agent": agent, "data": data})
            }
        }
    }

    /// The `not JSON` reply for an unparseable line (SPEC.md 7.2).
    pub fn not_json() -> Self {
        Outgoing::Res {
            id: Value::Null,
            result: Err(BridgeError::bad_request("not JSON")),
        }
    }
}

/// A message received from a client.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Req {
        id: Value,
        op: String,
        args: Value,
    },
    /// Reply to a daemon-originated request.
    Res {
        id: Value,
        result: OpResult,
    },
    /// Clients do not send events; ignored.
    Evt,
}

/// Parse one decoded JSON message. On failure returns the id to reply to
/// (`null` when none could be found) and a `bad_request` error. Unknown
/// fields are ignored (SPEC.md 8.1).
pub fn parse_incoming(v: Value) -> Result<Incoming, (Value, BridgeError)> {
    let Value::Object(mut m) = v else {
        return Err((
            Value::Null,
            BridgeError::bad_request("message must be an object"),
        ));
    };
    let id = m.remove("id").unwrap_or(Value::Null);
    let valid_id = matches!(id, Value::String(_) | Value::Number(_));
    match m.get("t").and_then(Value::as_str) {
        Some("req") => {
            if !valid_id {
                return Err((id, BridgeError::bad_request("req needs an id")));
            }
            let Some(op) = m.get("op").and_then(Value::as_str).map(str::to_owned) else {
                return Err((id, BridgeError::bad_request("req needs a string op")));
            };
            let args = match m.remove("args") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(a @ Value::Object(_)) => a,
                Some(_) => return Err((id, BridgeError::bad_request("args must be an object"))),
            };
            Ok(Incoming::Req { id, op, args })
        }
        Some("res") => {
            let ok = m.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let result = if ok {
                Ok(m.remove("result").unwrap_or(Value::Object(Map::new())))
            } else {
                Err(BridgeError::from_reply(
                    m.get("error").unwrap_or(&Value::Null),
                ))
            };
            Ok(Incoming::Res { id, result })
        }
        Some("evt") => Ok(Incoming::Evt),
        _ => Err((id, BridgeError::bad_request("unknown message type"))),
    }
}

/// The agent-facing operations an adapter can perform (SPEC.md 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentOp {
    Read,
    Fill,
    Submit,
    Steer,
}

impl AgentOp {
    pub const ALL: [AgentOp; 4] = [
        AgentOp::Read,
        AgentOp::Fill,
        AgentOp::Submit,
        AgentOp::Steer,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AgentOp::Read => "read",
            AgentOp::Fill => "fill",
            AgentOp::Submit => "submit",
            AgentOp::Steer => "steer",
        }
    }
    pub fn parse(s: &str) -> Option<AgentOp> {
        AgentOp::ALL.into_iter().find(|o| o.as_str() == s)
    }
}

/// The adapter that handles an op. On the wire these are strings, so later
/// phases add variants (`"editor"`) without a protocol change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Adapter {
    Plugin,
    Editor,
}

impl Adapter {
    pub fn as_str(self) -> &'static str {
        match self {
            Adapter::Plugin => "plugin",
            Adapter::Editor => "editor",
        }
    }
}

/// The `ops` map (SPEC.md 9.2): each op's adapter, or `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpsMap {
    pub read: Option<Adapter>,
    pub fill: Option<Adapter>,
    pub submit: Option<Adapter>,
    pub steer: Option<Adapter>,
}

impl OpsMap {
    pub fn get(&self, op: AgentOp) -> Option<Adapter> {
        match op {
            AgentOp::Read => self.read,
            AgentOp::Fill => self.fill,
            AgentOp::Submit => self.submit,
            AgentOp::Steer => self.steer,
        }
    }
    pub fn set(&mut self, op: AgentOp, a: Option<Adapter>) {
        match op {
            AgentOp::Read => self.read = a,
            AgentOp::Fill => self.fill = a,
            AgentOp::Submit => self.submit = a,
            AgentOp::Steer => self.steer = a,
        }
    }
    pub fn to_json(&self) -> Value {
        let f = |a: Option<Adapter>| a.map_or(Value::Null, |a| json!(a.as_str()));
        json!({
            "read": f(self.read),
            "fill": f(self.fill),
            "submit": f(self.submit),
            "steer": f(self.steer),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_op_is_bad_request_with_id() {
        let (id, e) = parse_incoming(json!({"t":"req","id":1,"args":{}})).unwrap_err();
        assert_eq!(id, json!(1));
        assert_eq!(e.code, ErrorCode::BadRequest);
    }

    #[test]
    fn error_reply_keeps_known_code_else_unavailable() {
        assert_eq!(
            BridgeError::from_reply(&json!({"code":"not_applied"})).code,
            ErrorCode::NotApplied
        );
        assert_eq!(
            BridgeError::from_reply(&json!({"message":"x"})).code,
            ErrorCode::Unavailable
        );
        assert_eq!(
            BridgeError::from_reply(&json!({"code":"weird"})).code,
            ErrorCode::Unavailable
        );
    }

    #[test]
    fn not_json_shape() {
        assert_eq!(
            Outgoing::not_json().to_json(),
            json!({"t":"res","id":null,"ok":false,"error":{"code":"bad_request","message":"not JSON"}})
        );
    }

    #[test]
    fn roles_parse() {
        assert_eq!(Role::parse("editor-call"), Some(Role::EditorCall));
        assert_eq!(Role::parse("admin"), None);
    }
}
