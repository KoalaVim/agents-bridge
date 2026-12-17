//! Listener, first-byte sniff, idle timer, shutdown (SPEC.md 4.5, 7.1).

use crate::blog;
use crate::config::Config;
use crate::log::{self, Level};
use crate::state::Bridge;
use crate::{discovery, http, jsonl, lock, paths, persist};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

/// A running server (see [`start`]).
pub struct Running {
    pub port: u16,
    pub addr: SocketAddr,
    pub token: String,
    pub bridge: Arc<Bridge>,
    /// Completes after the shutdown sequence (bridge.json removed, lock released).
    pub join: JoinHandle<()>,
}

/// Start a server in `config.dir`. `Ok(None)` when another instance already
/// holds the lock (nothing is bound or written). Does not install signal
/// handlers; see [`run`].
pub async fn start(config: Config) -> io::Result<Option<Running>> {
    paths::ensure_dir(&config.dir)?;
    log::init(&config.dir);
    let (ppid, pcmd) = log::launcher();
    // Lock before bind: a second instance must not touch bridge.json.
    let Some(lock) = lock::try_acquire(&config.dir)? else {
        blog!(
            Level::Info,
            "serve.skipped",
            reason = "another server holds the lock",
            pid = std::process::id(),
            launcher_pid = ppid.map_or("-".to_owned(), |p| p.to_string()),
            launcher_cmd = pcmd.as_deref().unwrap_or("-")
        );
        return Ok(None);
    };
    let agents = persist::load(&config.dir, crate::now_ms(), config.prune_age);
    let bridge = Bridge::new(config, agents);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;
    let writer = persist::spawn_writer(bridge.clone());
    // Settings are read once, here (SPEC.md 4.7); a bad file never stops us.
    let settings = crate::config::load_editor_pane(&bridge.config.dir);
    for w in &settings.warnings {
        blog!(Level::Warn, "config.invalid", problem = w);
    }
    // bridge.json only after bind.
    let mut disc = discovery::current(addr.port(), bridge.token.clone());
    disc.editor_pane = settings.pane;
    discovery::write(&bridge.config.dir, &disc)?;
    blog!(
        Level::Info,
        "serve.start",
        pid = std::process::id(),
        port = addr.port(),
        version = env!("CARGO_PKG_VERSION"),
        dir = config_dir_display(&bridge),
        launcher_pid = ppid.map_or("-".to_owned(), |p| p.to_string()),
        launcher_cmd = pcmd.as_deref().unwrap_or("-")
    );
    let token = bridge.token.clone();
    let b = bridge.clone();
    let join = tokio::spawn(async move {
        accept_loop(b.clone(), listener).await;
        shutdown_sequence(&b, writer).await;
        drop(lock);
    });
    Ok(Some(Running {
        port: addr.port(),
        addr,
        token,
        bridge,
        join,
    }))
}

fn config_dir_display(bridge: &Bridge) -> String {
    bridge.config.dir.display().to_string()
}

/// Run the server until it shuts down: on idle, the `shutdown` op, or
/// SIGINT/SIGTERM/SIGHUP. Returns Ok immediately when another instance is
/// already running.
pub async fn run(config: Config) -> io::Result<()> {
    // Before start(): once bridge.json exists, a console event must already
    // reach our handler, not the default one (which kills without cleanup).
    #[cfg(windows)]
    win_signal::install();
    let Some(r) = start(config).await? else {
        return Ok(());
    };
    let b = r.bridge.clone();
    tokio::spawn(async move {
        let sig = wait_for_signal().await;
        b.request_shutdown(&format!("signal {sig}"));
    });
    let _ = r.join.await;
    #[cfg(windows)]
    win_signal::mark_finished();
    Ok(())
}

#[cfg(unix)]
async fn wait_for_signal() -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut a), Ok(mut b), Ok(mut c)) = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! { _ = a.recv() => "SIGINT", _ = b.recv() => "SIGTERM", _ = c.recv() => "SIGHUP" }
}

#[cfg(windows)]
async fn wait_for_signal() -> &'static str {
    win_signal::wait().await;
    "console-event"
}

#[cfg(not(any(unix, windows)))]
async fn wait_for_signal() -> &'static str {
    let _ = tokio::signal::ctrl_c().await;
    "ctrl-c"
}

/// Windows console control handling. The handler runs on a system thread and
/// Windows terminates the process as soon as it returns, so for close/logoff/
/// shutdown events it blocks until `run` has finished the shutdown sequence
/// (drafts flushed, bridge.json removed), capped below the ~5 s OS limit.
#[cfg(windows)]
mod win_signal {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::Duration;
    use tokio::sync::Notify;
    use windows_sys::Win32::Foundation::{BOOL, FALSE, TRUE};
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_LOGOFF_EVENT,
        CTRL_SHUTDOWN_EVENT,
    };

    const MAX_BLOCK: Duration = Duration::from_millis(4500);

    static NOTIFY: OnceLock<Notify> = OnceLock::new();
    static FINISHED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
    static INSTALLED: AtomicBool = AtomicBool::new(false);

    fn notify() -> &'static Notify {
        NOTIFY.get_or_init(Notify::new)
    }

    pub fn mark_finished() {
        *FINISHED.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        FINISHED.1.notify_all();
    }

    unsafe extern "system" fn handler(ctrl: u32) -> BOOL {
        match ctrl {
            CTRL_C_EVENT | CTRL_BREAK_EVENT => {
                notify().notify_one();
                TRUE
            }
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
                notify().notify_one();
                let g = FINISHED.0.lock().unwrap_or_else(|e| e.into_inner());
                let _ = FINISHED.1.wait_timeout_while(g, MAX_BLOCK, |done| !*done);
                TRUE
            }
            _ => FALSE,
        }
    }

    /// Install the handler (once). Events that arrive before [`wait`] is
    /// polled are kept as a stored `Notify` permit.
    pub fn install() {
        if !INSTALLED.swap(true, Ordering::SeqCst) {
            notify();
            // SAFETY: `handler` is a valid PHANDLER_ROUTINE for the process lifetime.
            unsafe { SetConsoleCtrlHandler(Some(handler), TRUE) };
        }
    }

    pub async fn wait() {
        install();
        notify().notified().await;
    }
}

async fn accept_loop(bridge: Arc<Bridge>, listener: TcpListener) {
    let mut shutdown = bridge.shutdown.subscribe();
    let mut conns = JoinSet::new();
    let mut reason = "listener ended";
    loop {
        let idle_at =
            tokio::time::Instant::from_std(bridge.activity.last() + bridge.config.idle_exit);
        tokio::select! {
            _ = shutdown.wait_for(|v| *v) => break,
            acc = listener.accept() => {
                if let Ok((stream, _)) = acc {
                    let b = bridge.clone();
                    conns.spawn(handle_conn(b, stream));
                }
            }
            Some(_) = conns.join_next(), if !conns.is_empty() => {
                // A connection ended: the idle clock starts from now.
                bridge.activity.touch();
            }
            _ = tokio::time::sleep_until(idle_at) => {
                let no_sessions = bridge.lock().sessions.is_empty();
                if !no_sessions {
                    // Open sessions keep the server up; idle time restarts.
                    bridge.activity.touch();
                } else if bridge.activity.last().elapsed() >= bridge.config.idle_exit {
                    reason = "idle timeout";
                    break;
                }
            }
        }
    }
    // Stop accepting, then let connections close their sessions and sockets.
    drop(listener);
    bridge.request_shutdown(reason);
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while conns.join_next().await.is_some() {}
    })
    .await;
    conns.abort_all();
}

async fn shutdown_sequence(bridge: &Arc<Bridge>, writer: persist::PersistWriter) {
    // Close every remaining session: pending daemon requests fail `unavailable`.
    let ids: Vec<_> = bridge.lock().sessions.keys().cloned().collect();
    for id in ids {
        bridge.close_session(&id);
    }
    writer.shutdown().await;
    discovery::remove_if_ours(&bridge.config.dir, std::process::id());
    blog!(
        Level::Info,
        "serve.stop",
        pid = std::process::id(),
        uptime_ms = bridge.started.elapsed().as_millis()
    );
}

/// Sniff the first non-whitespace byte and pick the transport.
async fn handle_conn(bridge: Arc<Bridge>, mut stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let Some((first, initial)) = sniff(&mut stream, bridge.config.first_byte_timeout).await else {
        return;
    };
    match first {
        b'{' => jsonl::serve(bridge, stream, initial).await,
        // An ASCII letter starts an HTTP request line.
        b if b.is_ascii_alphabetic() => {
            let Ok(local) = stream.local_addr() else {
                return;
            };
            http::serve(bridge, stream, initial, local.port()).await
        }
        _ => {}
    }
}

/// Read until the first non-whitespace byte. Returns that byte and everything
/// read so far (leading whitespace included), or `None` on EOF, error or
/// timeout.
async fn sniff(stream: &mut TcpStream, timeout: Duration) -> Option<(u8, Vec<u8>)> {
    let read = async {
        let mut seen = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            seen.extend_from_slice(&chunk[..n]);
            if let Some(i) = seen.iter().position(|b| !b.is_ascii_whitespace()) {
                let first = seen[i];
                return Some((first, seen));
            }
            if seen.len() > crate::config::MAX_LINE {
                return None;
            }
        }
    };
    tokio::time::timeout(timeout, read).await.ok().flatten()
}
