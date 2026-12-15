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

/// cmd.exe built-ins, which are runnable without any file on PATH.
#[cfg(windows)]
const CMD_BUILTINS: &[&str] = &[
    "assoc", "break", "call", "cd", "chdir", "cls", "color", "copy", "date", "del", "dir", "echo",
    "endlocal", "erase", "exit", "for", "ftype", "goto", "if", "md", "mkdir", "mklink", "move",
    "path", "pause", "popd", "prompt", "pushd", "rd", "rem", "ren", "rename", "rmdir", "set",
    "setlocal", "shift", "start", "time", "title", "type", "ver", "verify", "vol",
];

/// The command word of `cmd`: a leading `"quoted path"` or the first word.
#[cfg(windows)]
fn first_word(cmd: &str) -> &str {
    let t = cmd.trim_start();
    match t.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => t.split_whitespace().next().unwrap_or(""),
    }
}

/// Whether cmd.exe would find `cmd`'s command word: a built-in, an explicit
/// path, or a file in the current dir or on PATH (with PATHEXT extensions).
/// Needed because `cmd /d /s /c "..."` exits 1, not 9009, for an unknown
/// command, so its exit code can't tell "not found" from a failing editor.
#[cfg(windows)]
fn resolvable(cmd: &str) -> bool {
    use crate::drivers::herdr_app::{lookup_in, path_exts};
    let word = first_word(cmd);
    if word.is_empty() {
        return false;
    }
    let lower = word.to_ascii_lowercase();
    if CMD_BUILTINS.contains(&lower.as_str()) {
        return true;
    }
    let mut exts = path_exts(std::env::var_os("PATHEXT").as_deref());
    if Path::new(word).extension().is_some() {
        exts.insert(0, String::new());
    }
    let with_ext = |base: &Path| {
        exts.iter().any(|e| {
            let mut s = base.as_os_str().to_owned();
            s.push(e);
            Path::new(&s).is_file()
        })
    };
    if word.contains(['\\', '/', ':']) {
        return with_ext(Path::new(word));
    }
    if std::env::current_dir().is_ok_and(|d| with_ext(&d.join(word))) {
        return true;
    }
    lookup_in(word, std::env::var_os("PATH").as_deref(), &exts, &[]).is_some()
}

#[cfg(windows)]
fn run_candidate(cmd: &str, file: &Path) -> Option<i32> {
    use std::os::windows::process::CommandExt;
    if !resolvable(cmd) {
        return None;
    }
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
        assert!(skip("/usr/local/bin/agents-bridge editor"));
        assert!(skip("agents-bridge editor"));
        assert!(!skip("code -w"));
    }

    #[cfg(windows)]
    #[test]
    fn first_word_handles_quotes() {
        use super::first_word;
        assert_eq!(first_word("code -w"), "code");
        assert_eq!(
            first_word(r#""C:\Program Files\ed.exe" -w"#),
            r"C:\Program Files\ed.exe"
        );
        assert_eq!(first_word("   "), "");
    }

    #[cfg(windows)]
    #[test]
    fn resolvable_builtins_and_missing() {
        use super::resolvable;
        assert!(resolvable("start /wait notepad"));
        assert!(resolvable("REM nothing"));
        assert!(!resolvable("surely-no-such-editor-xyz"));
        assert!(!resolvable(r"C:\no\such\dir\ed.exe"));
    }
}
