//! Windows-only server tests: default state dir, single instance, detach, and
//! console control events.
#![cfg(windows)]

mod common;
use common::*;
use serde_json::json;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Console::{
    AllocConsole, GenerateConsoleCtrlEvent, GetConsoleWindow, CTRL_BREAK_EVENT,
};

const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

fn wait_gone(p: &Path, timeout: Duration) -> bool {
    let end = Instant::now() + timeout;
    while p.exists() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[test]
fn default_location_is_localappdata() {
    let tmp = tempfile::tempdir().unwrap();
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let la = tmp.path().join("local");
    std::fs::create_dir_all(&la).unwrap();
    let expect = la.join("agents-bridge");
    let envs = |c: &mut Command| {
        c.env_remove("AGENTS_BRIDGE_DIR")
            .env("LOCALAPPDATA", &la)
            .env("PATH", &empty)
            .stdin(Stdio::null());
    };
    let mut c = Command::new(bin());
    c.arg("serve").stdout(Stdio::null());
    envs(&mut c);
    let mut child = KillOnDrop(c.spawn().unwrap());
    assert!(
        wait_disc(&expect, None, WAIT).is_some(),
        "bridge.json at default"
    );
    assert!(expect.join("bridge.json").exists());
    let mut s = Command::new(bin());
    s.arg("stop").stdout(Stdio::null());
    envs(&mut s);
    assert!(s.status().unwrap().success());
    child.wait_exit(WAIT).expect("server exited");
    assert!(!expect.join("bridge.json").exists());
}

#[test]
fn second_serve_exits_zero() {
    let s = Server::start();
    let before = std::fs::read(s.dir.join("bridge.json")).unwrap();
    let out = s.cli(&["serve"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(s.dir.join("bridge.json")).unwrap(), before);
}

#[tokio::test]
async fn detach_outlives_launcher() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let start = Instant::now();
    let mut l = KillOnDrop(
        Command::new(bin())
            .args(["serve", "--detach"])
            .env("AGENTS_BRIDGE_DIR", &dir)
            .env("PATH", &empty)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let st = l.wait_exit(Duration::from_secs(3)).expect("launcher exits");
    assert!(st.success());
    assert!(start.elapsed() < Duration::from_secs(3));
    let d = read_disc(&dir).expect("bridge.json");
    assert_ne!(d.pid, l.pid());
    assert!(!alive(l.pid()), "launcher has exited");
    assert!(alive(d.pid), "detached server still alive");
    let mut c = Client::connect(d.port).await;
    c.hello(&d.token, "ui", "x").await;
    drop(c);
    let out = cli_in(&dir, &["stop"], &[]);
    assert!(out.status.success());
    assert!(wait_gone(&dir.join("bridge.json"), WAIT));
}

#[tokio::test]
async fn ctrl_break_flushes_and_cleans_up() {
    // CI runners may have no console. Without one, GenerateConsoleCtrlEvent
    // cannot reach the child, so allocate one in this process first; the child
    // inherits it (it only gets its own process group, not a new console).
    unsafe {
        if GetConsoleWindow().is_null() {
            AllocConsole();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let mut child = KillOnDrop(
        Command::new(bin())
            .arg("serve")
            .env("AGENTS_BRIDGE_DIR", &dir)
            .env("PATH", &empty)
            .env("AGENTS_BRIDGE_TEST_BUNDLE_ROOT", &empty)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .unwrap(),
    );
    let d = wait_disc(&dir, None, WAIT).expect("bridge.json");
    let mut ui = Client::connect(d.port).await;
    ui.hello(&d.token, "ui", "t").await;
    ui.ok(
        "draft.put",
        json!({"agent": "app:t1", "text": "x", "base": 0}),
    )
    .await;
    let ok = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.pid()) };
    assert_ne!(ok, 0, "GenerateConsoleCtrlEvent failed");
    child.wait_exit(WAIT).expect("server exits on CTRL_BREAK");
    assert!(!dir.join("bridge.json").exists());
    assert!(dir.join("drafts.json").exists());
}
