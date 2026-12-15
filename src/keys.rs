//! Agent keys (SPEC.md 5.1): `<host>:<id>[@<scope>]` or `session:<id>`.
//!
//! Pure; no I/O. `Display` gives the normalised string form, which is what the
//! state maps are keyed by (an empty scope is dropped).

use crate::proto::BridgeError;
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AgentKey {
    /// `<host>:<id>[@<scope>]`; `scope` is `None` for no scope or an empty one.
    Host {
        host: String,
        id: String,
        scope: Option<String>,
    },
    /// `session:<id>`; everything after `session:` is the id.
    Session { id: String },
}

impl AgentKey {
    /// Parse a key; a malformed key is `bad_request`.
    pub fn parse(s: &str) -> Result<AgentKey, BridgeError> {
        let bad = |why: &str| BridgeError::bad_request(format!("bad agent key {s:?}: {why}"));
        let (host, rest) = s.split_once(':').ok_or_else(|| bad("missing ':'"))?;
        if !valid_host(host) {
            return Err(bad("host must match [a-z][a-z0-9-]{0,31}"));
        }
        if host == "session" {
            if rest.is_empty() {
                return Err(bad("empty id"));
            }
            return Ok(AgentKey::Session {
                id: rest.to_string(),
            });
        }
        let (id, scope) = match rest.split_once('@') {
            Some((id, scope)) => (id, Some(scope)),
            None => (rest, None),
        };
        if id.is_empty() {
            return Err(bad("empty id"));
        }
        Ok(AgentKey::Host {
            host: host.to_string(),
            id: id.to_string(),
            scope: scope.filter(|s| !s.is_empty()).map(str::to_string),
        })
    }

    pub fn is_session(&self) -> bool {
        matches!(self, AgentKey::Session { .. })
    }
}

impl fmt::Display for AgentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentKey::Host {
                host,
                id,
                scope: None,
            } => write!(f, "{host}:{id}"),
            AgentKey::Host {
                host,
                id,
                scope: Some(scope),
            } => write!(f, "{host}:{id}@{scope}"),
            AgentKey::Session { id } => write!(f, "session:{id}"),
        }
    }
}

impl FromStr for AgentKey {
    type Err = BridgeError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AgentKey::parse(s)
    }
}

fn valid_host(h: &str) -> bool {
    let b = h.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(h: &str, i: &str, s: Option<&str>) -> AgentKey {
        AgentKey::Host {
            host: h.into(),
            id: i.into(),
            scope: s.map(Into::into),
        }
    }

    #[test]
    fn scoped_host_key() {
        let k = AgentKey::parse("app:t1@/tmp/hc.sock").unwrap();
        assert_eq!(k, host("app", "t1", Some("/tmp/hc.sock")));
        assert!(!k.is_session());
        assert_eq!(k.to_string(), "app:t1@/tmp/hc.sock");
    }

    #[test]
    fn empty_scope_equals_no_scope() {
        let a = AgentKey::parse("herdr:p1@").unwrap();
        let b = AgentKey::parse("herdr:p1").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.to_string(), "herdr:p1");
        assert_eq!(b.to_string(), "herdr:p1");
    }

    #[test]
    fn session_id_may_contain_at() {
        let k = AgentKey::parse("session:abc@def").unwrap();
        assert_eq!(
            k,
            AgentKey::Session {
                id: "abc@def".into()
            }
        );
        assert!(k.is_session());
        assert_eq!(k.to_string(), "session:abc@def");
    }

    #[test]
    fn scope_splits_on_first_at() {
        let k = AgentKey::parse("app:t1@a@b").unwrap();
        assert_eq!(k, host("app", "t1", Some("a@b")));
    }

    #[test]
    fn malformed_keys_are_bad_request() {
        let long = format!("a{}:x", "b".repeat(32));
        for s in [
            "Herdr:1",
            "app:",
            "nocolon",
            "",
            ":x",
            "1app:x",
            "-a:x",
            "app:@scope",
            "session:",
            "a_b:x",
            long.as_str(),
        ] {
            let e = AgentKey::parse(s).unwrap_err();
            assert_eq!(e.code, crate::proto::ErrorCode::BadRequest, "{s}");
        }
    }

    #[test]
    fn host_length_limit() {
        let ok = format!("a{}:x", "b".repeat(31));
        assert!(AgentKey::parse(&ok).is_ok());
    }

    #[test]
    fn host_with_digits_and_dashes() {
        assert_eq!(AgentKey::parse("a-1:x").unwrap(), host("a-1", "x", None));
    }

    #[test]
    fn display_round_trips() {
        for s in ["herdr:p1", "app:t1@/tmp/x", "session:abc@def", "session:z"] {
            let k: AgentKey = s.parse().unwrap();
            assert_eq!(k.to_string(), s);
            assert_eq!(AgentKey::parse(&k.to_string()).unwrap(), k);
        }
    }
}
