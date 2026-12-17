//! The editor round trip, server side (SPEC.md 10): per-agent lanes of read
//! and deliver jobs, and the answers to `editor.call`.
//!
//! Lane state lives in [`State`] under the one std mutex, which is never held
//! across an `.await`. Each job carries a oneshot the waiting op awaits. A
//! pending job's timer starts after the driver's press attempt finishes, and
//! every timer carries the job's generation so a late timer can never expire
//! a newer job.

use crate::agent_ops::KeyItem;
use crate::blog;
use crate::drafts::{BridgeWrite, Reason};
use crate::drivers::PressKey;
use crate::log::{digest, Level};
use crate::now_ms;
use crate::ops::agent_entry;
use crate::proto::{AgentOp, BridgeError, ErrorCode, OpResult, Outgoing, Role};
use crate::session::SessionId;
use crate::state::{Bridge, State};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[derive(Debug)]
pub enum JobKind {
    /// Read the prompt box; `by` is the name of the `agent.read` caller.
    Read { by: Option<String> },
    /// Deliver this text into the prompt box.
    Deliver(String),
    /// Press these keys and text in the agent's terminal, `gap` apart. It
    /// has no editor phase: it runs alone as soon as it is pending.
    Keys { items: Vec<KeyItem>, gap: Duration },
}

impl JobKind {
    fn name(&self) -> &'static str {
        match self {
            JobKind::Read { .. } => "read",
            JobKind::Deliver(_) => "deliver",
            JobKind::Keys { .. } => "keys",
        }
    }
}

#[derive(Debug)]
pub struct Job {
    pub gen: u64,
    pub kind: JobKind,
    pub tx: oneshot::Sender<Result<(), BridgeError>>,
    /// When the press attempt returned (log only).
    pub pressed: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for an `editor.call`.
    Waiting,
    /// A read was taken and the file is being read.
    Taken,
    /// A delivery was answered; waiting for that session to close.
    AwaitingClose { session: SessionId },
}

#[derive(Debug, Default)]
pub struct Lane {
    pub queue: VecDeque<Job>,
    pub pending: Option<(Job, Phase)>,
}

/// Queue a job. The returned receiver resolves when the job ends.
pub fn enqueue(
    bridge: &Arc<Bridge>,
    canonical: &str,
    kind: JobKind,
) -> oneshot::Receiver<Result<(), BridgeError>> {
    let (tx, rx) = oneshot::channel();
    let start = {
        let mut st = bridge.lock();
        st.next_gen += 1;
        let gen = st.next_gen;
        st.lanes
            .entry(canonical.to_owned())
            .or_default()
            .queue
            .push_back(Job {
                gen,
                kind,
                tx,
                pressed: None,
            });
        promote(&mut st, canonical)
    };
    start_all(bridge, start.into_iter().map(|g| (canonical.to_owned(), g)));
    rx
}

/// Await a job's outcome.
pub async fn wait(rx: oneshot::Receiver<Result<(), BridgeError>>) -> Result<(), BridgeError> {
    match rx.await {
        Ok(r) => r,
        Err(_) => Err(BridgeError::unavailable("bridge shutting down")),
    }
}

/// If nothing is pending, make the next queued job pending and return its
/// generation (the caller then calls [`start_all`]). Drops an empty lane.
fn promote(st: &mut State, canonical: &str) -> Option<u64> {
    let lane = st.lanes.get_mut(canonical)?;
    if lane.pending.is_none() {
        if let Some(job) = lane.queue.pop_front() {
            let gen = job.gen;
            lane.pending = Some((job, Phase::Waiting));
            return Some(gen);
        }
        st.lanes.remove(canonical);
    }
    None
}

/// Start the press-then-timer task for each newly pending job.
pub fn start_all(bridge: &Arc<Bridge>, starts: impl IntoIterator<Item = (String, u64)>) {
    if *bridge.shutdown.borrow() {
        return;
    }
    for (canonical, gen) in starts {
        let bridge = bridge.clone();
        tokio::spawn(async move {
            let keys = keys_job(&bridge.lock(), &canonical, gen);
            if let Some((items, gap)) = keys {
                run_keys(&bridge, &canonical, gen, items, gap).await;
                return;
            }
            let kind = lane_kind(&bridge.lock(), &canonical, gen);
            blog!(
                Level::Info,
                "roundtrip.start",
                agent = &canonical,
                gen = gen,
                kind = kind
            );
            // A failed press is ignored: the timer below still runs.
            let _ = bridge.press(&canonical, PressKey::Editor).await;
            if let Some((job, _)) = bridge
                .lock()
                .lanes
                .get_mut(&canonical)
                .and_then(|l| l.pending.as_mut())
                .filter(|(j, _)| j.gen == gen)
            {
                job.pressed = Some(Instant::now());
            }
            blog!(
                Level::Info,
                "roundtrip.timer",
                agent = &canonical,
                gen = gen,
                timeout_ms = bridge.config.round_trip.as_millis()
            );
            tokio::time::sleep(bridge.config.round_trip).await;
            let next = expire(&mut bridge.lock(), &canonical, gen);
            start_all(&bridge, next.map(|g| (canonical.clone(), g)));
        });
    }
}

/// The pending job's items and gap when it is the keys job `gen`.
fn keys_job(st: &State, canonical: &str, gen: u64) -> Option<(Vec<KeyItem>, Duration)> {
    match st.lanes.get(canonical)?.pending.as_ref()? {
        (
            Job {
                gen: g,
                kind: JobKind::Keys { items, gap },
                ..
            },
            _,
        ) if *g == gen => Some((items.clone(), *gap)),
        _ => None,
    }
}

/// Press a keys job, then end it and start the next job. The lane is held
/// meanwhile, so nothing else for the agent starts.
async fn run_keys(
    bridge: &Arc<Bridge>,
    canonical: &str,
    gen: u64,
    items: Vec<KeyItem>,
    gap: Duration,
) {
    let r = bridge.press_keys(canonical, &items, gap).await;
    let next = finish(&mut bridge.lock(), canonical, gen, r.map(|_| ()));
    start_all(bridge, next.map(|g| (canonical.to_owned(), g)));
}

fn lane_kind(st: &State, canonical: &str, gen: u64) -> &'static str {
    st.lanes
        .get(canonical)
        .and_then(|l| l.pending.as_ref())
        .filter(|(j, _)| j.gen == gen)
        .map_or("?", |(j, _)| j.kind.name())
}

/// Expire the pending job if it is still `gen` and waiting. Returns the next
/// job's generation when one was promoted.
fn expire(st: &mut State, canonical: &str, gen: u64) -> Option<u64> {
    let lane = st.lanes.get_mut(canonical)?;
    match &lane.pending {
        Some((job, Phase::Waiting)) if job.gen == gen => {}
        _ => return None,
    }
    let (job, _) = lane.pending.take()?;
    blog!(
        Level::Info,
        "roundtrip.expired",
        agent = canonical,
        gen = gen,
        kind = job.kind.name(),
        since_press_ms = job.pressed.map_or(0, |p| p.elapsed().as_millis())
    );
    st.expired_at.insert(canonical.to_owned(), Instant::now());
    if let JobKind::Deliver(text) = &job.kind {
        let now = now_ms();
        st.entry(canonical, now)
            .draft
            .add_history(text, Reason::Expired, now);
        st.mark_dirty();
        st.emit("expired", canonical, json!({"text": text}));
    }
    let _ = job.tx.send(Err(BridgeError::new(
        ErrorCode::Expired,
        "no editor call arrived in time",
    )));
    promote(st, canonical)
}

/// Confirm the pending delivery when it is `gen` (if given) and awaiting a
/// close (of `session`, if given). Returns the next job's generation.
fn confirm(
    st: &mut State,
    canonical: &str,
    gen: Option<u64>,
    session: Option<&str>,
) -> Option<u64> {
    let lane = st.lanes.get_mut(canonical)?;
    match &lane.pending {
        Some((job, Phase::AwaitingClose { session: s }))
            if gen.map_or(true, |g| g == job.gen) && session.map_or(true, |x| x == s) => {}
        _ => return None,
    }
    let (job, _) = lane.pending.take()?;
    blog!(
        Level::Info,
        "delivered",
        agent = canonical,
        gen = job.gen,
        via = if session.is_some() { "close" } else { "guard" },
        since_press_ms = job.pressed.map_or(0, |p| p.elapsed().as_millis())
    );
    // The box now holds the delivered text: it is at least as new as the draft.
    st.mark_synced(canonical, now_ms());
    st.emit("delivered", canonical, json!({}));
    let _ = job.tx.send(Ok(()));
    promote(st, canonical)
}

/// Confirm every delivery awaiting the close of `session`.
pub fn confirm_session(st: &mut State, session: &str) -> Vec<(String, u64)> {
    let lanes: Vec<String> = st.lanes.keys().cloned().collect();
    lanes
        .into_iter()
        .filter_map(|c| confirm(st, &c, None, Some(session)).map(|g| (c, g)))
        .collect()
}

/// End the pending job `gen` with `result` and promote the next.
fn finish(
    st: &mut State,
    canonical: &str,
    gen: u64,
    result: Result<(), BridgeError>,
) -> Option<u64> {
    let lane = st.lanes.get_mut(canonical)?;
    if !matches!(&lane.pending, Some((j, _)) if j.gen == gen) {
        return None;
    }
    let (job, _) = lane.pending.take()?;
    let _ = job.tx.send(result);
    promote(st, canonical)
}

/// What `editor.call` found pending, decided under the lock.
enum Taken {
    Deliver { gen: u64, text: String },
    Read { gen: u64, by: Option<String> },
    Nothing,
}

/// `editor.call {agent, file}` (SPEC.md 10.3).
pub async fn editor_call(bridge: &Arc<Bridge>, session: &str, args: &Value) -> OpResult {
    let file = match args.get("file") {
        Some(Value::String(f)) => f.clone(),
        _ => return Err(BridgeError::bad_request("file must be a string")),
    };
    let started = Instant::now();
    let (canonical, first, taken, expired_ago) = {
        let mut st = bridge.lock();
        let (_, canonical) = agent_entry(&mut st, args)?;
        let e = st.entry(&canonical, now_ms());
        let first = !e.editor_seen;
        e.editor_seen = true;
        st.mark_dirty();
        let taken = match st
            .lanes
            .get_mut(&canonical)
            .and_then(|l| l.pending.as_mut())
        {
            Some((job, phase @ Phase::Waiting)) => match &job.kind {
                JobKind::Deliver(text) => {
                    let t = Taken::Deliver {
                        gen: job.gen,
                        text: text.clone(),
                    };
                    *phase = Phase::AwaitingClose {
                        session: session.to_owned(),
                    };
                    t
                }
                JobKind::Read { by } => {
                    let t = Taken::Read {
                        gen: job.gen,
                        by: by.clone(),
                    };
                    *phase = Phase::Taken;
                    t
                }
                // The keys are being pressed: not an editor round trip.
                JobKind::Keys { .. } => Taken::Nothing,
            },
            _ => Taken::Nothing,
        };
        let expired_ago = st
            .expired_at
            .get(&canonical)
            .map(|t| t.elapsed().as_millis());
        (canonical, first, taken, expired_ago)
    };
    let (case, gen) = match &taken {
        Taken::Deliver { gen, .. } => ("1-deliver", Some(*gen)),
        Taken::Read { gen, .. } => ("2-read", Some(*gen)),
        Taken::Nothing => ("3-nothing-pending", None),
    };
    blog!(
        Level::Info,
        "editor.call",
        session = session,
        agent = &canonical,
        file = &file,
        case = case,
        gen = gen.map_or("-".to_owned(), |g| g.to_string()),
        first = first,
        // For case 3: how long ago the agent's last round trip expired.
        since_expiry_ms = match gen {
            None => expired_ago.map_or("-".to_owned(), |m| m.to_string()),
            Some(_) => "-".to_owned(),
        }
    );

    let result = match taken {
        Taken::Deliver { gen, text } => answer_deliver(bridge, &canonical, gen, text, &file).await,
        Taken::Read { gen, by } => answer_read(bridge, &canonical, gen, by, &file).await,
        Taken::Nothing => answer_open(bridge, &canonical, &file).await,
    };
    blog!(
        Level::Info,
        "editor.answer",
        session = session,
        agent = &canonical,
        answer = match &result {
            Ok(v) if v.get("write").is_some() => "write",
            Ok(v) if v.get("read").is_some() => "read",
            Ok(v) if v.get("opened").is_some() => "opened",
            Ok(_) => "fallback",
            Err(_) => "error",
        },
        ms = started.elapsed().as_millis()
    );
    if first {
        bridge.lock().emit_draft_changed(&canonical, None);
    }
    result
}

async fn answer_deliver(
    bridge: &Arc<Bridge>,
    canonical: &str,
    gen: u64,
    text: String,
    file: &str,
) -> OpResult {
    if let Ok(old) = tokio::fs::read_to_string(file).await {
        if !old.trim().is_empty() && old != text {
            let now = now_ms();
            let mut st = bridge.lock();
            st.entry(canonical, now)
                .draft
                .add_history(&old, Reason::Fill, now);
            st.mark_dirty();
        }
    }
    blog!(
        Level::Info,
        "deliver.write",
        agent = canonical,
        gen = gen,
        text = digest(&text)
    );
    let (b, c) = (bridge.clone(), canonical.to_owned());
    tokio::spawn(async move {
        tokio::time::sleep(b.config.confirm_guard).await;
        let next = confirm(&mut b.lock(), &c, Some(gen), None);
        start_all(&b, next.map(|g| (c.clone(), g)));
    });
    Ok(json!({"write": text}))
}

async fn answer_read(
    bridge: &Arc<Bridge>,
    canonical: &str,
    gen: u64,
    by: Option<String>,
    file: &str,
) -> OpResult {
    let read = tokio::fs::read_to_string(file).await;
    let (next, answer) = {
        let mut st = bridge.lock();
        match read {
            Err(e) => {
                let err = BridgeError::unavailable(format!("cannot read the prompt file: {e}"));
                (
                    finish(&mut st, canonical, gen, Err(err)),
                    json!({"fallback": true}),
                )
            }
            Ok(text) => {
                write_draft(&mut st, canonical, &text, by.as_deref());
                st.mark_synced(canonical, now_ms());
                (
                    finish(&mut st, canonical, gen, Ok(())),
                    json!({"read": true}),
                )
            }
        }
    };
    start_all(bridge, next.map(|g| (canonical.to_owned(), g)));
    Ok(answer)
}

/// Replace the draft with `text` and announce it if it changed.
fn write_draft(st: &mut State, canonical: &str, text: &str, by: Option<&str>) -> bool {
    let now = now_ms();
    let changed = st
        .entry(canonical, now)
        .draft
        .bridge_write(text, BridgeWrite::Replace, now);
    st.mark_dirty();
    if changed {
        st.emit_draft_changed(canonical, by);
    }
    changed
}

/// Where `editor.open` goes: the claimant, else every ready `editor`-role
/// subscriber. Empty when nobody listens.
fn open_targets(st: &State, canonical: &str) -> Vec<SessionId> {
    if let Some(c) = st.claims.get(canonical) {
        return vec![c.clone()];
    }
    st.sessions
        .values()
        .filter(|s| {
            s.is_ready()
                && s.role == Some(Role::Editor)
                && s.subscribed_to(canonical, |k| st.resolve(k))
        })
        .map(|s| s.id.clone())
        .collect()
}

async fn answer_open(bridge: &Arc<Bridge>, canonical: &str, file: &str) -> OpResult {
    let fallback = |why: &str| {
        blog!(
            Level::Info,
            "editor.fallback",
            agent = canonical,
            reason = why
        );
        Ok(json!({"fallback": true}))
    };
    {
        let st = bridge.lock();
        if open_targets(&st, canonical).is_empty() {
            return fallback("no claimant or editor subscriber");
        }
        if st.ops(canonical).get(AgentOp::Fill).is_none() {
            return fallback("no fill path");
        }
    }
    let Ok(text) = tokio::fs::read_to_string(file).await else {
        return fallback("cannot read the file");
    };
    let mut st = bridge.lock();
    let targets = open_targets(&st, canonical);
    if targets.is_empty() {
        return fallback("no claimant or editor subscriber");
    }
    // The draft wins when it changed after the box was last synced, is not
    // blank and differs from the box (SPEC.md 10.3 case 3).
    let now = now_ms();
    let e = st.entry(canonical, now);
    let draft_wins = e.box_rev.unwrap_or(0) < e.draft.rev
        && !e.draft.text.trim().is_empty()
        && e.draft.text != text;
    if draft_wins {
        e.draft.add_history(&text, Reason::Replaced, now);
        e.draft.touch(now);
        st.mark_dirty();
    } else {
        write_draft(&mut st, canonical, &text, None);
        st.mark_synced(canonical, now);
    }
    let d = &st.agents[canonical].draft;
    let data = json!({"text": d.text, "rev": d.rev});
    for id in targets {
        if let Some(s) = st.sessions.get(&id) {
            blog!(
                Level::Info,
                "editor.open",
                agent = canonical,
                claimant = &s.name,
                session = &id,
                rev = d.rev,
                case = if draft_wins {
                    "3-draft-newer"
                } else {
                    "3-box-wins"
                },
                text = digest(&d.text)
            );
            s.send(Outgoing::evt("editor.open", canonical, data.clone()));
        }
    }
    Ok(json!({"opened": true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::HashMap;

    fn bridge() -> Arc<Bridge> {
        Bridge::new(Config::with_dir("/nonexistent".into()), HashMap::new())
    }

    fn job(gen: u64, kind: JobKind) -> (Job, oneshot::Receiver<Result<(), BridgeError>>) {
        let (tx, rx) = oneshot::channel();
        (
            Job {
                gen,
                kind,
                tx,
                pressed: None,
            },
            rx,
        )
    }

    #[test]
    fn late_timer_for_old_generation_does_not_expire_newer_job() {
        let b = bridge();
        let mut st = b.lock();
        let (j, mut rx) = job(7, JobKind::Deliver("x".into()));
        let lane = st.lanes.entry("nvim:1".into()).or_default();
        lane.pending = Some((j, Phase::Waiting));
        assert_eq!(expire(&mut st, "nvim:1", 6), None);
        assert!(rx.try_recv().is_err());
        assert!(st.lanes["nvim:1"].pending.is_some());
        expire(&mut st, "nvim:1", 7);
        let r = rx.try_recv().unwrap();
        assert_eq!(r.unwrap_err().code, ErrorCode::Expired);
        assert!(st.lanes.is_empty());
        assert_eq!(st.agents["nvim:1"].draft.history[0].reason, Reason::Expired);
    }

    #[test]
    fn expiry_promotes_next_and_taken_jobs_do_not_expire() {
        let b = bridge();
        let mut st = b.lock();
        let (j1, _r1) = job(1, JobKind::Read { by: None });
        let (j2, _r2) = job(2, JobKind::Read { by: None });
        let lane = st.lanes.entry("a:1".into()).or_default();
        lane.pending = Some((j1, Phase::Taken));
        lane.queue.push_back(j2);
        assert_eq!(expire(&mut st, "a:1", 1), None);
        assert_eq!(finish(&mut st, "a:1", 1, Ok(())), Some(2));
        assert_eq!(st.lanes["a:1"].pending.as_ref().unwrap().0.gen, 2);
    }
}
