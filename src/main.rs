//! `agents-bridge` entry point: argv -> mode.

use agents_bridge::client::BridgeClient;
use agents_bridge::config::{Config, START_WAIT};
use agents_bridge::{discovery, server};
use anyhow::Context;
use std::time::{Duration, Instant};

const SHORT: Duration = Duration::from_secs(1);

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("serve") => {
            let detach = args.iter().skip(1).any(|a| a == "--detach");
            if args.iter().skip(1).any(|a| a != "--detach") {
                usage();
            }
            if detach {
                detach_serve()?
            } else {
                serve()?
            }
        }
        Some("editor") => agents_bridge::editor_cmd::run(&args[1..]),
        Some("status") => status()?,
        Some("stop") => stop()?,
        Some("config") if args.len() == 1 => config()?,
        _ => usage(),
    };
    std::process::exit(code);
}

fn usage() -> ! {
    eprintln!("usage: agents-bridge serve [--detach] | status | stop | config | editor <file>");
    std::process::exit(2);
}

fn serve() -> anyhow::Result<i32> {
    let config = Config::from_env().context("cannot resolve state dir")?;
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(server::run(config)).context("server failed")?;
    Ok(0)
}

/// Re-exec `serve` in its own session and wait for its `bridge.json`.
fn detach_serve() -> anyhow::Result<i32> {
    let config = Config::from_env().context("cannot resolve state dir")?;
    let previous = discovery::read(&config.dir).ok().map(|d| d.pid);
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    // The server's log should name who asked for it, not this short-lived
    // process: pass our own parent on.
    if std::env::var_os(agents_bridge::log::LAUNCHER_PID).is_none() {
        let (ppid, pcmd) = agents_bridge::log::parent();
        if let Some(p) = ppid {
            cmd.env(agents_bridge::log::LAUNCHER_PID, p.to_string());
            cmd.env(agents_bridge::log::LAUNCHER_CMD, pcmd.unwrap_or_default());
        }
    }
    cmd.arg("serve")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no Rust state.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = cmd.spawn().context("cannot start server")?;
    let deadline = Instant::now() + START_WAIT;
    loop {
        if let Ok(d) = discovery::read(&config.dir) {
            if Some(d.pid) != previous {
                return Ok(0);
            }
        }
        // The child exits at once when another server already holds the lock.
        if let Some(status) = child.try_wait()? {
            return Ok(if status.success() { 0 } else { 1 });
        }
        if Instant::now() >= deadline {
            eprintln!("agents-bridge: server did not start in time");
            return Ok(1);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn status() -> anyhow::Result<i32> {
    let config = Config::from_env()?;
    if discovery::read(&config.dir).is_err() {
        println!("not running");
        return Ok(1);
    }
    match BridgeClient::connect_hello(&config.dir, "ui", "agents-bridge-status", SHORT) {
        Ok(c) => {
            let d = c.discovery;
            println!(
                "running: pid {}, port {}, version {}",
                d.pid, d.port, d.version
            );
            Ok(0)
        }
        Err(e) => {
            println!("not answering ({e})");
            Ok(1)
        }
    }
}

/// Print the editor pane settings a server started now would use. Reads the
/// file only; never starts or contacts the server.
fn config() -> anyhow::Result<i32> {
    let config = Config::from_env()?;
    let l = agents_bridge::config::load_editor_pane(&config.dir);
    println!("direction {}", l.pane.direction.as_str());
    println!("size {}", l.pane.size);
    match &l.source {
        Some(p) => println!("source {}", p.display()),
        None => println!("source defaults"),
    }
    for w in &l.warnings {
        eprintln!("agents-bridge: warning: {w}");
    }
    Ok(0)
}

fn stop() -> anyhow::Result<i32> {
    let config = Config::from_env()?;
    if discovery::read(&config.dir).is_err() {
        println!("not running");
        return Ok(0);
    }
    let mut client =
        match BridgeClient::connect_hello(&config.dir, "ui", "agents-bridge-stop", SHORT) {
            Ok(c) => c,
            Err(e) => {
                // Stale bridge.json from a dead server counts as stopped.
                println!("not answering ({e}); nothing to stop");
                return Ok(0);
            }
        };
    // The server may close before we read the reply; that is fine.
    let _ = client.request("shutdown", serde_json::json!({}));
    let deadline = Instant::now() + START_WAIT;
    while Instant::now() < deadline {
        if discovery::read(&config.dir).is_err() {
            println!("stopped");
            return Ok(0);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    eprintln!("agents-bridge: server did not stop in time");
    Ok(1)
}
