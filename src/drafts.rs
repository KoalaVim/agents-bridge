//! Drafts and history (SPEC.md 6). Pure: callers pass `now` (Unix ms).

use crate::proto::{BridgeError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// History cap per agent (SPEC.md 6.4).
pub const HISTORY_CAP: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Forced,
    Fill,
    Expired,
    Replaced,
    Restored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: u64,
    pub text: String,
    /// Unix milliseconds.
    pub at: u64,
    pub reason: Reason,
}

/// One agent's draft. Serialized as-is into `drafts.json` (SPEC.md 6.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    pub rev: u64,
    /// Unix ms of the last read or write; drives pruning.
    pub touched: u64,
    /// Last history id issued; ids only increase.
    pub hseq: u64,
    /// Newest first, at most [`HISTORY_CAP`].
    pub history: Vec<HistoryEntry>,
}

/// A write the bridge makes on its own (SPEC.md 6.3); no revision check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeWrite {
    /// Plugin read result, editor-path read, `editor.open` capture: old text
    /// goes to history as `replaced`; no bump when equal.
    Replace,
    /// Successful submit or steer: text becomes `""`; always bumps `rev`.
    Clear,
    /// `history.restore`: old text goes to history as `restored`; no bump when equal.
    Restore,
}

impl Draft {
    /// A fresh draft: `{text: "", rev: 0}`.
    pub fn new(now: u64) -> Draft {
        Draft {
            text: String::new(),
            rev: 0,
            touched: now,
            hseq: 0,
            history: Vec::new(),
        }
    }

    pub fn touch(&mut self, now: u64) {
        self.touched = now;
    }

    /// Client write (SPEC.md 6.2). `Ok(true)` when a new revision was made
    /// (emit `draft.changed`), `Ok(false)` for the idempotent equal write.
    /// A conflict is `Err(conflict)` with `data {text, rev}`.
    pub fn put(
        &mut self,
        text: &str,
        base: u64,
        force: bool,
        now: u64,
    ) -> Result<bool, BridgeError> {
        self.touched = now;
        if text == self.text {
            return Ok(false);
        }
        if base != self.rev && !force {
            return Err(BridgeError::new(ErrorCode::Conflict, "stale base revision")
                .with_data(json!({"text": self.text, "rev": self.rev})));
        }
        if force {
            let old = std::mem::take(&mut self.text);
            self.add_history(&old, Reason::Forced, now);
        }
        self.text = text.to_string();
        self.rev += 1;
        Ok(true)
    }

    /// Bridge write (SPEC.md 6.3). Returns true when `rev` changed.
    pub fn bridge_write(&mut self, text: &str, kind: BridgeWrite, now: u64) -> bool {
        self.touched = now;
        let reason = match kind {
            BridgeWrite::Clear => {
                self.text.clear();
                self.rev += 1;
                return true;
            }
            BridgeWrite::Replace => Reason::Replaced,
            BridgeWrite::Restore => Reason::Restored,
        };
        if text == self.text {
            return false;
        }
        let old = std::mem::take(&mut self.text);
        self.add_history(&old, reason, now);
        self.text = text.to_string();
        self.rev += 1;
        true
    }

    /// Add a text to history (blank ignored, duplicates moved to front, cap 20).
    pub fn add_history(&mut self, text: &str, reason: Reason, now: u64) {
        if text.trim().is_empty() {
            return;
        }
        self.history.retain(|e| e.text != text);
        self.hseq += 1;
        self.history.insert(
            0,
            HistoryEntry {
                id: self.hseq,
                text: text.to_string(),
                at: now,
                reason,
            },
        );
        self.history.truncate(HISTORY_CAP);
    }

    /// `history.restore` (SPEC.md 6.4). Unknown id is `bad_request`.
    /// Returns true when `rev` changed. The restored entry stays in history.
    pub fn restore(&mut self, id: u64, now: u64) -> Result<bool, BridgeError> {
        let text = self
            .history
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.text.clone())
            .ok_or_else(|| BridgeError::bad_request(format!("unknown history id {id}")))?;
        Ok(self.bridge_write(&text, BridgeWrite::Restore, now))
    }
}

/// Merge on linking (SPEC.md 6.5): `a` is the session record, `b` the host
/// record (if any). Returns the host's new draft. Entries keep their ids; on
/// a collision the older (later-sorted) entry gets a fresh id above both
/// `hseq` values.
pub fn merge(a: Draft, b: Option<Draft>, now: u64) -> Draft {
    let Some(b) = b else {
        return a;
    };
    let (kept, other) = if b.text.is_empty() {
        (a.text.clone(), b.text.clone())
    } else {
        (b.text.clone(), a.text.clone())
    };
    let other = if b.text.is_empty() { None } else { Some(other) };
    let mut next = a.hseq.max(b.hseq);
    let mut all: Vec<HistoryEntry> = Vec::new();
    if let Some(o) = other {
        if !o.trim().is_empty() && o != kept {
            next += 1;
            all.push(HistoryEntry {
                id: next,
                text: o,
                at: now,
                reason: Reason::Replaced,
            });
        }
    }
    all.extend(b.history);
    all.extend(a.history);
    all.sort_by_key(|e| std::cmp::Reverse(e.at)); // stable
    let mut seen_text = std::collections::HashSet::new();
    all.retain(|e| seen_text.insert(e.text.clone()));
    let mut seen_id = std::collections::HashSet::new();
    for e in &mut all {
        if !seen_id.insert(e.id) {
            next += 1;
            e.id = next;
            seen_id.insert(next);
        }
    }
    all.truncate(HISTORY_CAP);
    let hseq = next.max(all.iter().map(|e| e.id).max().unwrap_or(0));
    Draft {
        text: kept,
        rev: a.rev.max(b.rev) + 1,
        touched: now,
        hseq,
        history: all,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str, rev: u64) -> Draft {
        let mut d = Draft::new(0);
        d.text = text.into();
        d.rev = rev;
        d
    }

    fn entry(id: u64, text: &str, at: u64) -> HistoryEntry {
        HistoryEntry {
            id,
            text: text.into(),
            at,
            reason: Reason::Forced,
        }
    }

    #[test]
    fn fresh_draft() {
        let d = Draft::new(5);
        assert_eq!((d.text.as_str(), d.rev, d.hseq), ("", 0, 0));
        assert!(d.history.is_empty());
    }

    #[test]
    fn equal_text_with_stale_base_is_noop() {
        let mut d = draft("a", 3);
        assert_eq!(d.put("a", 1, false, 9), Ok(false));
        assert_eq!(d.rev, 3);
        assert!(d.history.is_empty());
    }

    #[test]
    fn stale_base_conflicts_with_data() {
        let mut d = draft("a", 3);
        let e = d.put("b", 1, false, 9).unwrap_err();
        assert_eq!(e.code, ErrorCode::Conflict);
        assert_eq!(e.data, Some(json!({"text": "a", "rev": 3})));
        assert_eq!((d.text.as_str(), d.rev), ("a", 3));
    }

    #[test]
    fn accepted_put_does_not_add_history() {
        let mut d = draft("a", 3);
        assert_eq!(d.put("b", 3, false, 9), Ok(true));
        assert_eq!((d.text.as_str(), d.rev), ("b", 4));
        assert!(d.history.is_empty());
    }

    #[test]
    fn forced_write_records_history() {
        let mut d = draft("a", 3);
        assert_eq!(d.put("b", 1, true, 9), Ok(true));
        assert_eq!((d.text.as_str(), d.rev), ("b", 4));
        assert_eq!(d.history[0].text, "a");
        assert_eq!(d.history[0].reason, Reason::Forced);
    }

    #[test]
    fn replace_with_same_text_keeps_rev() {
        let mut d = draft("a", 3);
        assert!(!d.bridge_write("a", BridgeWrite::Replace, 9));
        assert_eq!(d.rev, 3);
        assert!(d.history.is_empty());
        assert!(d.bridge_write("z", BridgeWrite::Replace, 9));
        assert_eq!(d.rev, 4);
        assert_eq!(d.history[0].reason, Reason::Replaced);
    }

    #[test]
    fn clear_always_bumps() {
        let mut d = draft("a", 3);
        assert!(d.bridge_write("", BridgeWrite::Clear, 9));
        assert_eq!((d.text.as_str(), d.rev), ("", 4));
        assert!(d.history.is_empty());
        assert!(d.bridge_write("", BridgeWrite::Clear, 9));
        assert_eq!(d.rev, 5);
    }

    #[test]
    fn history_caps_at_20() {
        let mut d = Draft::new(0);
        for i in 1..=21 {
            d.add_history(&format!("t{i}"), Reason::Fill, i);
        }
        assert_eq!(d.history.len(), HISTORY_CAP);
        assert_eq!(d.history[0].text, "t21");
        assert!(d.history.iter().all(|e| e.text != "t1"));
    }

    #[test]
    fn duplicate_moves_to_front() {
        let mut d = Draft::new(0);
        d.add_history("a", Reason::Fill, 1);
        d.add_history("b", Reason::Fill, 2);
        d.add_history("a", Reason::Expired, 3);
        let texts: Vec<_> = d.history.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["a", "b"]);
        assert_eq!(d.history[0].reason, Reason::Expired);
    }

    #[test]
    fn blank_ignored_on_forced_write() {
        let mut d = draft("   ", 1);
        assert_eq!(d.put("x", 0, true, 9), Ok(true));
        assert!(d.history.is_empty());
        assert_eq!(d.hseq, 0);
    }

    #[test]
    fn restore_entry() {
        let mut d = draft("cur", 7);
        d.hseq = 5;
        d.history = vec![entry(5, "old", 1)];
        assert_eq!(d.restore(5, 9), Ok(true));
        assert_eq!((d.text.as_str(), d.rev), ("old", 8));
        assert_eq!(d.history[0].text, "cur");
        assert_eq!(d.history[0].reason, Reason::Restored);
        assert!(d.history.iter().any(|e| e.id == 5 && e.text == "old"));
    }

    #[test]
    fn restore_unknown_id() {
        let mut d = draft("cur", 7);
        let e = d.restore(999, 9).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
    }

    #[test]
    fn history_ids_strictly_increase() {
        let mut d = Draft::new(0);
        let mut last = 0;
        for i in 0..30 {
            d.add_history(&format!("t{}", i % 7), Reason::Fill, i);
            assert!(d.history[0].id > last);
            last = d.history[0].id;
        }
    }

    #[test]
    fn merge_both_non_empty() {
        let m = merge(draft("s", 2), Some(draft("h", 5)), 100);
        assert_eq!((m.text.as_str(), m.rev), ("h", 6));
        let e = m.history.iter().find(|e| e.text == "s").unwrap();
        assert_eq!(e.reason, Reason::Replaced);
    }

    #[test]
    fn merge_host_empty() {
        let m = merge(draft("s", 2), Some(draft("", 1)), 100);
        assert_eq!((m.text.as_str(), m.rev), ("s", 3));
    }

    #[test]
    fn merge_ids_stay_unique() {
        let mut a = draft("s", 2);
        a.hseq = 4;
        a.history = (1..=4)
            .map(|i| entry(i, &format!("a{i}"), i * 10))
            .collect();
        let mut b = draft("h", 5);
        b.hseq = 7;
        b.history = (1..=4)
            .map(|i| entry(i, &format!("b{i}"), i * 10 + 5))
            .collect();
        let mut m = merge(a, Some(b), 1000);
        let mut ids: Vec<_> = m.history.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), m.history.len());
        assert_eq!(m.history.len(), 9);
        let max = m.history.iter().map(|e| e.id).max().unwrap();
        assert!(m.hseq >= max);
        m.add_history("new", Reason::Fill, 2000);
        assert!(m.history[0].id > max);
    }

    #[test]
    fn merge_without_host_record() {
        let a = draft("s", 2);
        assert_eq!(merge(a.clone(), None, 100), a);
    }
}
