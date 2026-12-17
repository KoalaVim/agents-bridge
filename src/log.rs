//! Debug log `<state dir>/bridge.log` (SPEC.md 4.2.1): one line per event,
//! `<RFC3339 UTC, ms> <LEVEL> <event> key=value ...`. Size-capped with one
//! rotated file. Tokens and draft texts are never logged (see [`digest`]).
//!
//! The level comes from `AGENTS_BRIDGE_LOG` (`off|error|info|debug`, default
//! `info`). Use the [`blog!`] macro; it is a no-op until [`init`] has run.

use std::fmt::{Display, Write as _};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

pub const FILE: &str = "bridge.log";
/// Rotate when the file reaches this size.
pub const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Level::Off),
            "error" => Some(Level::Error),
            "warn" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Level::Off => "OFF",
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
        }
    }
}

struct Inner {
    file: Option<File>,
    size: u64,
}

pub struct Logger {
    path: PathBuf,
    level: Level,
    cap: u64,
    inner: Mutex<Inner>,
}

impl Logger {
    pub fn new(path: PathBuf, level: Level, cap: u64) -> Logger {
        let file = open(&path);
        let size = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        Logger {
            path,
            level,
            cap,
            inner: Mutex::new(Inner { file, size }),
        }
    }

    pub fn enabled(&self, level: Level) -> bool {
        level != Level::Off && level <= self.level
    }

    /// Write one event (if its level is enabled). Failures are ignored: the
    /// log must never break the bridge.
    pub fn log(&self, level: Level, event: &str, fields: &[(&str, &dyn Display)]) {
        if !self.enabled(level) {
            return;
        }
        let mut line = format_line(crate::now_ms(), level, event, fields);
        line.push('\n');
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.size >= self.cap {
            g.file = None;
            let old = rotated(&self.path);
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&self.path, &old);
            g.file = open(&self.path);
            g.size = 0;
        }
        if g.file.is_none() {
            g.file = open(&self.path);
        }
        if let Some(f) = g.file.as_mut() {
            if f.write_all(line.as_bytes()).is_ok() {
                g.size += line.len() as u64;
            }
        }
    }
}

fn rotated(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

fn open(path: &Path) -> Option<File> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path).ok()
}

/// `2026-12-15T10:11:12.345Z` for Unix milliseconds.
pub fn rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms % 1000
    )
}

/// One log line, without the newline.
pub fn format_line(ms: u64, level: Level, event: &str, fields: &[(&str, &dyn Display)]) -> String {
    let mut s = format!("{} {:<5} {event}", rfc3339(ms), level.name());
    for (k, v) in fields {
        let _ = write!(s, " {k}=");
        push_value(&mut s, &v.to_string());
    }
    s
}

fn push_value(out: &mut String, v: &str) {
    let plain = !v.is_empty()
        && v.chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && c != '"' && c != '=' && c != '\\');
    if plain {
        out.push_str(v);
        return;
    }
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// What to log in place of a draft text: its length and a short hash.
pub fn digest(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("len={} hash={:08x}", text.len(), h >> 32)
}

static LEVEL: AtomicU8 = AtomicU8::new(0);
static LOGGER: Mutex<Option<Arc<Logger>>> = Mutex::new(None);

/// Open `<dir>/bridge.log` as the process log. Level from `AGENTS_BRIDGE_LOG`.
/// Calling it again replaces the logger.
pub fn init(dir: &Path) {
    let level = std::env::var("AGENTS_BRIDGE_LOG")
        .ok()
        .and_then(|v| Level::parse(&v))
        .unwrap_or(Level::Info);
    if level == Level::Off {
        LEVEL.store(0, Ordering::Relaxed);
        *LOGGER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    }
    let logger = Arc::new(Logger::new(dir.join(FILE), level, MAX_BYTES));
    *LOGGER.lock().unwrap_or_else(|e| e.into_inner()) = Some(logger);
    LEVEL.store(level as u8, Ordering::Relaxed);
}

pub fn enabled(level: Level) -> bool {
    (level as u8) <= LEVEL.load(Ordering::Relaxed) && level != Level::Off
}

#[doc(hidden)]
pub fn emit(level: Level, event: &str, fields: &[(&str, &dyn Display)]) {
    let logger = LOGGER.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(l) = logger {
        l.log(level, event, fields);
    }
}

/// The process that started us: its pid and command line, for `serve.start`.
/// A detached child gets them from `serve --detach` through the environment.
pub fn launcher() -> (Option<u32>, Option<String>) {
    if let Ok(pid) = std::env::var(LAUNCHER_PID) {
        let cmd = std::env::var(LAUNCHER_CMD).ok().filter(|c| !c.is_empty());
        return (pid.parse().ok(), cmd);
    }
    parent()
}

pub const LAUNCHER_PID: &str = "AGENTS_BRIDGE_LAUNCHER_PID";
pub const LAUNCHER_CMD: &str = "AGENTS_BRIDGE_LAUNCHER_CMD";

/// This process's parent: pid and command line (unix only; `ps` is used for
/// the command line, which is cut at 300 chars).
pub fn parent() -> (Option<u32>, Option<String>) {
    #[cfg(unix)]
    {
        // SAFETY: getppid has no preconditions.
        let ppid = unsafe { libc::getppid() };
        if ppid <= 0 {
            return (None, None);
        }
        let cmd = std::process::Command::new("ps")
            .args(["-o", "command=", "-p", &ppid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .chars()
                    .take(300)
                    .collect()
            })
            .filter(|c: &String| !c.is_empty());
        (Some(ppid as u32), cmd)
    }
    #[cfg(not(unix))]
    {
        (None, None)
    }
}

/// `blog!(Level::Info, "event", key = value, ...)`: values are formatted with
/// `Display` only when the level is enabled.
#[macro_export]
macro_rules! blog {
    ($lvl:expr, $ev:expr $(, $k:ident = $v:expr)* $(,)?) => {
        if $crate::log::enabled($lvl) {
            $crate::log::emit(
                $lvl,
                $ev,
                &[$((stringify!($k), &$v as &dyn ::std::fmt::Display)),*],
            );
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_format() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        // 2026-12-15T10:11:12.345Z
        assert_eq!(rfc3339(1_797_329_472_345), "2026-12-15T10:11:12.345Z");
        // Leap day.
        assert_eq!(rfc3339(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
    }

    #[test]
    fn line_format_and_quoting() {
        let line = format_line(
            0,
            Level::Info,
            "hello",
            &[
                ("session", &"s1"),
                ("name", &"a b"),
                ("empty", &""),
                ("q", &"x\"y=z"),
            ],
        );
        assert_eq!(
            line,
            "1970-01-01T00:00:00.000Z INFO  hello session=s1 name=\"a b\" empty=\"\" q=\"x\\\"y=z\""
        );
        assert!(!line.contains('\n'));
        let multi = format_line(0, Level::Debug, "e", &[("t", &"a\nb")]);
        assert!(multi.ends_with("t=\"a\\nb\"") && !multi.contains('\n'));
    }

    #[test]
    fn level_parsing_and_filter() {
        assert_eq!(Level::parse("DEBUG"), Some(Level::Debug));
        assert_eq!(Level::parse("warn"), Some(Level::Warn));
        assert_eq!(Level::parse("off"), Some(Level::Off));
        assert_eq!(Level::parse("loud"), None);
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(FILE);
        let l = Logger::new(p.clone(), Level::Info, MAX_BYTES);
        l.log(Level::Debug, "hidden", &[]);
        l.log(Level::Info, "shown", &[]);
        l.log(Level::Error, "bad", &[]);
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("hidden") && s.contains(" shown") && s.contains(" ERROR bad"));
        let off = Logger::new(t.path().join("off.log"), Level::Off, MAX_BYTES);
        off.log(Level::Error, "x", &[]);
        assert_eq!(
            std::fs::read_to_string(t.path().join("off.log")).unwrap(),
            ""
        );
    }

    #[test]
    fn rotation_keeps_one_old_file() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(FILE);
        let l = Logger::new(p.clone(), Level::Info, 300);
        for i in 0..40 {
            l.log(Level::Info, "evt", &[("i", &i)]);
        }
        let old = std::fs::read_to_string(rotated(&p)).unwrap();
        let cur = std::fs::read_to_string(&p).unwrap();
        assert!(!old.is_empty() && !cur.is_empty());
        assert!(cur.len() < 300 + 80, "current file stays near the cap");
        assert!(cur.contains("i=39"));
        assert!(!t.path().join("bridge.log.2").exists());
    }

    #[cfg(unix)]
    #[test]
    fn file_mode_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(FILE);
        Logger::new(p.clone(), Level::Info, MAX_BYTES).log(Level::Info, "x", &[]);
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn digest_hides_the_text() {
        let d = digest("my secret prompt");
        assert!(d.starts_with("len=16 hash="));
        assert!(!d.contains("secret"));
        assert_eq!(d, digest("my secret prompt"));
        assert_ne!(d, digest("my secret prompt!"));
    }
}
