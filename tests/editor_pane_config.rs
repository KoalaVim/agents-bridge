//! `config.json` editor pane settings (SPEC.md 4.7): published in
//! `bridge.json`, bad values warned in `bridge.log`, `agents-bridge config`.

mod common;
use common::*;
use serde_json::json;
use std::path::PathBuf;

/// Start a server whose state dir already holds `config.json` = `content`.
fn start_with_config(content: Option<&str>) -> Server {
    let tmp = tempfile::tempdir().unwrap();
    let dir: PathBuf = tmp.path().join("state");
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(c) = content {
        std::fs::write(dir.join("config.json"), c).unwrap();
    }
    Server::start_in(tmp, dir, &[])
}

fn log(s: &Server) -> String {
    std::fs::read_to_string(s.dir.join("bridge.log")).unwrap_or_default()
}

#[test]
fn defaults_are_published_without_a_file() {
    let s = start_with_config(None);
    assert_eq!(
        s.disc.raw["editor_pane"],
        json!({"direction": "right", "size": 0.5})
    );
    assert!(!log(&s).contains(" WARN "), "{}", log(&s));
}

#[test]
fn settings_are_published() {
    let s = start_with_config(Some(
        r#"{"editor_pane": {"direction": "down", "size": 0.35}}"#,
    ));
    assert_eq!(
        s.disc.raw["editor_pane"],
        json!({"direction": "down", "size": 0.35})
    );
    assert!(!log(&s).contains(" WARN "));
}

#[test]
fn bad_file_gives_defaults_and_a_warning() {
    let s = start_with_config(Some("this is not json"));
    assert_eq!(
        s.disc.raw["editor_pane"],
        json!({"direction": "right", "size": 0.5})
    );
    let l = log(&s);
    let w = l
        .lines()
        .find(|l| l.contains(" WARN ") && l.contains("config.json"))
        .unwrap_or_else(|| panic!("no warning naming config.json: {l}"));
    assert!(w.contains("config.invalid"), "{w}");
}

#[test]
fn bad_size_keeps_the_good_direction_and_names_size() {
    let s = start_with_config(Some(
        r#"{"editor_pane": {"direction": "down", "size": 1.5}}"#,
    ));
    assert_eq!(
        s.disc.raw["editor_pane"],
        json!({"direction": "down", "size": 0.5})
    );
    let l = log(&s);
    assert!(
        l.lines()
            .any(|l| l.contains(" WARN ") && l.contains("size")),
        "{l}"
    );
}

fn config_cmd(dir: &std::path::Path) -> (i32, String) {
    let out = cli_in(dir, &["config"], &[]);
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn config_command_without_a_file_prints_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let (code, out) = config_cmd(tmp.path());
    assert_eq!(code, 0);
    assert!(out.contains("direction right"), "{out}");
    assert!(out.contains("size 0.5"), "{out}");
    assert!(out.contains("source defaults"), "{out}");
    // It never starts a server.
    assert!(!tmp.path().join("bridge.json").exists());
    assert!(!tmp.path().join("bridge.lock").exists());
}

#[test]
fn config_command_with_a_file_prints_values_and_path() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("config.json");
    std::fs::write(&file, r#"{"editor_pane": {"size": 0.4}}"#).unwrap();
    let (code, out) = config_cmd(tmp.path());
    assert_eq!(code, 0);
    assert!(out.contains("direction right"), "{out}");
    assert!(out.contains("size 0.4"), "{out}");
    assert!(out.contains(&format!("source {}", file.display())), "{out}");
    assert!(!tmp.path().join("bridge.json").exists());
}

#[test]
fn config_command_with_a_bad_file_still_exits_0() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("config.json"), "{").unwrap();
    let out = cli_in(tmp.path(), &["config"], &[]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("direction right") && stdout.contains("size 0.5"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("config.json"));
}
