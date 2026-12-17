//! `drafts.json` load/prune and the debounced writer task (SPEC.md 6.6).

use crate::drafts::Draft;
use crate::keys::AgentKey;
use crate::paths;
use crate::state::{AgentEntry, Bridge, State};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub const FILE: &str = "drafts.json";
const VERSION: u64 = 1;

/// Load `drafts.json` from `dir`. Anything unreadable or malformed yields an
/// empty map; individual invalid entries, entries under keys that are not
/// agent keys, and entries untouched for more than `prune_age` are skipped.
pub fn load(dir: &Path, now: u64, prune_age: Duration) -> HashMap<String, AgentEntry> {
    let mut out = HashMap::new();
    let Ok(bytes) = std::fs::read(dir.join(FILE)) else {
        return out;
    };
    let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(&bytes) else {
        return out;
    };
    if root.get("v").and_then(Value::as_u64) != Some(VERSION) {
        return out;
    }
    let Some(Value::Object(agents)) = root.get("agents") else {
        return out;
    };
    let max_age = prune_age.as_millis().min(u64::MAX as u128) as u64;
    for (k, v) in agents {
        let Ok(key) = AgentKey::parse(k) else {
            continue;
        };
        let Ok(draft) = serde_json::from_value::<Draft>(v.clone()) else {
            continue;
        };
        if now.saturating_sub(draft.touched) > max_age {
            continue;
        }
        out.insert(
            key.to_string(),
            AgentEntry {
                draft,
                editor_seen: false,
                box_rev: None,
            },
        );
    }
    out
}

/// Serialize the drafts as the `drafts.json` document.
pub fn snapshot(state: &State) -> Vec<u8> {
    let agents: serde_json::Map<String, Value> = state
        .agents
        .iter()
        .filter_map(|(k, e)| Some((k.clone(), serde_json::to_value(&e.draft).ok()?)))
        .collect();
    serde_json::to_vec(&json!({"v": VERSION, "agents": agents})).unwrap_or_default()
}

/// Snapshot under the lock, write outside it.
fn flush(bridge: &Bridge) {
    let bytes = snapshot(&bridge.lock());
    if let Err(e) = paths::write_atomic(&bridge.config.dir.join(FILE), &bytes) {
        eprintln!("agents-bridge: cannot write {FILE}: {e}");
    }
}

/// Handle to the background writer started by [`spawn_writer`].
pub struct PersistWriter {
    bridge: Arc<Bridge>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

/// Start the writer: every `bridge.persist` notification triggers a write
/// `flush_delay` later (changes in between coalesce). Write errors are logged
/// to stderr and otherwise ignored. Must be called inside a tokio runtime.
pub fn spawn_writer(bridge: Arc<Bridge>) -> PersistWriter {
    let (stop, mut stop_rx) = watch::channel(false);
    let b = bridge.clone();
    let task = tokio::spawn(async move {
        loop {
            // `notified` consumes the stored permit; a change that lands
            // while we sleep or write stores a new one, so none is lost.
            tokio::select! {
                _ = b.persist.notified() => {}
                _ = stop_rx.changed() => break,
            }
            tokio::select! {
                _ = tokio::time::sleep(b.config.flush_delay) => {}
                _ = stop_rx.changed() => break,
            }
            flush(&b);
        }
    });
    PersistWriter { bridge, stop, task }
}

impl PersistWriter {
    /// Write the current state now, synchronously (small file; no await).
    pub fn flush_now(&self) {
        flush(&self.bridge);
    }

    /// Stop the task, then do a final unconditional flush.
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
        flush(&self.bridge);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::drafts::Draft;

    fn draft(text: &str, touched: u64) -> Draft {
        Draft {
            text: text.into(),
            rev: 3,
            touched,
            hseq: 0,
            history: vec![],
        }
    }

    fn bridge(dir: &Path) -> Arc<Bridge> {
        let mut c = Config::with_dir(dir.to_path_buf());
        c.flush_delay = Duration::from_millis(20);
        Bridge::new(c, HashMap::new())
    }

    fn set(b: &Bridge, key: &str, text: &str) {
        let mut st = b.lock();
        st.entry(key, 1000).draft.text = text.into();
        st.mark_dirty();
    }

    const DAY: u64 = 24 * 3600 * 1000;
    const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

    fn write_doc(dir: &Path, doc: Value) {
        std::fs::write(dir.join(FILE), doc.to_string()).unwrap();
    }

    #[tokio::test]
    async fn change_is_written_within_a_second() {
        let t = tempfile::tempdir().unwrap();
        let b = bridge(t.path());
        let w = spawn_writer(b.clone());
        set(&b, "claude:/p", "hello");
        tokio::time::sleep(Duration::from_millis(600)).await;
        let loaded = load(t.path(), 1000, WEEK);
        assert_eq!(loaded["claude:/p"].draft.text, "hello");
        w.shutdown().await;
    }

    #[tokio::test]
    async fn change_during_write_window_is_not_lost() {
        let t = tempfile::tempdir().unwrap();
        let b = bridge(t.path());
        let w = spawn_writer(b.clone());
        set(&b, "claude:/p", "one");
        tokio::time::sleep(Duration::from_millis(40)).await;
        set(&b, "claude:/p", "two");
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(load(t.path(), 1000, WEEK)["claude:/p"].draft.text, "two");
        w.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_flushes_without_pending_notification() {
        let t = tempfile::tempdir().unwrap();
        let mut c = Config::with_dir(t.path().to_path_buf());
        c.flush_delay = Duration::from_secs(60);
        let b = Bridge::new(c, HashMap::new());
        let w = spawn_writer(b.clone());
        b.lock().entry("claude:/p", 1000).draft.text = "quiet".into(); // no mark_dirty
        w.shutdown().await;
        assert_eq!(load(t.path(), 1000, WEEK)["claude:/p"].draft.text, "quiet");
    }

    #[tokio::test]
    async fn flush_now_writes() {
        let t = tempfile::tempdir().unwrap();
        let b = bridge(t.path());
        let w = spawn_writer(b.clone());
        set(&b, "claude:/p", "now");
        w.flush_now();
        assert_eq!(load(t.path(), 1000, WEEK)["claude:/p"].draft.text, "now");
        w.shutdown().await;
    }

    #[test]
    fn corrupt_or_wrong_version_is_empty() {
        let t = tempfile::tempdir().unwrap();
        assert!(load(t.path(), 1, WEEK).is_empty()); // missing
        std::fs::write(t.path().join(FILE), "{not json").unwrap();
        assert!(load(t.path(), 1, WEEK).is_empty());
        write_doc(t.path(), json!({"v": 2, "agents": {}}));
        assert!(load(t.path(), 1, WEEK).is_empty());
    }

    #[test]
    fn old_entries_pruned() {
        let t = tempfile::tempdir().unwrap();
        let now = 100 * DAY;
        let old = serde_json::to_value(draft("old", now - 8 * DAY)).unwrap();
        let fresh = serde_json::to_value(draft("fresh", now - DAY)).unwrap();
        write_doc(
            t.path(),
            json!({"v": 1, "agents": {"claude:/old": old, "claude:/fresh": fresh}}),
        );
        let m = load(t.path(), now, WEEK);
        assert_eq!(m.len(), 1);
        assert_eq!(m["claude:/fresh"].draft.text, "fresh");
        assert!(!m["claude:/fresh"].editor_seen);
    }

    #[test]
    fn invalid_entries_skipped() {
        let t = tempfile::tempdir().unwrap();
        let good = serde_json::to_value(draft("good", 1000)).unwrap();
        write_doc(
            t.path(),
            json!({"v": 1, "agents": {
                "claude:/good": good,
                "claude:/bad": {"text": 5},
                "not a key": serde_json::to_value(draft("x", 1000)).unwrap(),
            }}),
        );
        let m = load(t.path(), 1000, WEEK);
        assert_eq!(m.len(), 1);
        assert!(m.contains_key("claude:/good"));
    }

    #[test]
    fn snapshot_round_trips() {
        let t = tempfile::tempdir().unwrap();
        let b = bridge(t.path());
        set(&b, "claude:/p", "text");
        std::fs::write(t.path().join(FILE), snapshot(&b.lock())).unwrap();
        assert_eq!(load(t.path(), 1000, WEEK)["claude:/p"].draft.text, "text");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unwritable_dir_does_not_panic() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        std::fs::set_permissions(t.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let b = bridge(t.path());
        let w = spawn_writer(b.clone());
        set(&b, "claude:/p", "x");
        tokio::time::sleep(Duration::from_millis(100)).await;
        w.flush_now();
        w.shutdown().await;
        std::fs::set_permissions(t.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}
