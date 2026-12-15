//! Fallback editor chain (SPEC.md 10.5): used whenever the bridge cannot take
//! the prompt file, so the editor key never hangs and never loses the prompt.

use std::path::Path;

const NO_EDITOR: &str =
    "agents-bridge: no editor to fall back to; set AGENTS_BRIDGE_FALLBACK_EDITOR";

/// The OS default editor, the last candidate.
#[cfg(windows)]
const DEFAULT_EDITOR: &str = "notepad";
#[cfg(not(windows))]
const DEFAULT_EDITOR: &str = "vi";

/// Candidate commands in order of preference.
fn candidates() -> Vec<String> {
    let mut v = Vec::new();
    for var in ["AGENTS_BRIDGE_FALLBACK_EDITOR", "VISUAL", "EDITOR"] {
        if let Ok(s) = std::env::var(var) {
            v.push(s);
        }
    }
    v.push(DEFAULT_EDITOR.to_owned());
    v
}

/// True when the candidate is empty or would run this program again.
fn skip(cmd: &str) -> bool {
    match cmd.split_whitespace().next() {
        None => true,
        Some(first) => Path::new(first)
            .file_name()
            .is_some_and(|n| n.to_string_lossy().contains("agents-bridge")),
    }
}

/// Run the first usable fallback editor on `file`; returns the exit code.
pub fn run(file: &Path) -> i32 {
    for cmd in candidates() {
        if skip(&cmd) {
            continue;
        }
        if let Some(code) = run_candidate(&cmd, file) {
            return code;
        }
    }
    eprintln!("{NO_EDITOR}");
    1
}

#[cfg(unix)]
fn run_candidate(cmd: &str, file: &Path) -> Option<i32> {
    let status = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{cmd} \"$@\""))
        .arg("sh")
        .arg(file)
        .status()
        .ok()?;
    match status.code() {
        Some(127) => None,
        // Killed by a signal: either the shell itself (no code), or a shell
        // that forked for `-c` (dash) and reports the editor's death as
        // 128+signal. Both become 128, whichever /bin/sh this is.
        Some(c) if is_signal_exit(c) => Some(128),
        Some(c) => Some(c),
        None => Some(128),
    }
}

/// A POSIX shell's exit code for a child killed by signal `n` is `128 + n`.
#[cfg(unix)]
fn is_signal_exit(code: i32) -> bool {
    (129..=128 + 64).contains(&code)
}

/// The `cmd /s /c` command string for `cmd` on `file`: `<cmd> "<file>"`. Passed
/// verbatim (with `/s`, cmd strips exactly the outer quotes added by the
/// caller), so a path with spaces stays one argument.
#[cfg_attr(not(windows), allow(dead_code))]
fn cmd_line(cmd: &str, file: &Path) -> String {
    format!("\"{cmd} \"{}\"\"", file.display())
}

#[cfg(windows)]
fn run_candidate(cmd: &str, file: &Path) -> Option<i32> {
    use std::os::windows::process::CommandExt;
    let comspec = std::env::var_os("ComSpec")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "cmd.exe".into());
    // `raw_arg`: std's MSVCRT-style quoting would break `/s /c "..."`.
    let status = std::process::Command::new(comspec)
        .args(["/d", "/s", "/c"])
        .raw_arg(cmd_line(cmd, file))
        .status()
        .ok()?;
    match status.code() {
        // cmd's "not recognized as a command" exit code.
        Some(9009) => None,
        Some(c) => Some(c),
        None => Some(128),
    }
}

#[cfg(test)]
mod tests {
    use super::{cmd_line, skip};
    use std::path::Path;

    #[test]
    fn cmd_line_wraps_command_and_quotes_file() {
        assert_eq!(
            cmd_line("code -w", Path::new(r"C:\tmp\p.md")),
            r#""code -w "C:\tmp\p.md"""#
        );
        assert_eq!(
            cmd_line("notepad", Path::new(r"C:\A B\p q.md")),
            r#""notepad "C:\A B\p q.md"""#
        );
    }

    #[test]
    fn skips_self_and_empty() {
        assert!(skip(""));
        assert!(skip("   "));
        assert!(skip("/usr/local/bin/agents-bridge-gedit"));
        assert!(skip("agents-bridge editor"));
        assert!(!skip("code -w"));
    }
}
