//! `bridge.lock` single-instance lock (SPEC.md 4.4).

use fs4::fs_std::FileExt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

pub const FILE: &str = "bridge.lock";

/// Exclusive advisory lock on `bridge.lock`; released when dropped (or when
/// the process dies).
#[derive(Debug)]
pub struct InstanceLock {
    file: File,
}

/// Try to take the instance lock in `dir` (which must exist). `Ok(None)` when
/// another instance holds it.
pub fn try_acquire(dir: &Path) -> io::Result<Option<InstanceLock>> {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let file = o.open(dir.join(FILE))?;
    // fs4 maps contention to Ok(false) on every OS (LockFileEx failing with
    // ERROR_LOCK_VIOLATION on Windows), so no error mapping is needed. std
    // opens with FILE_SHARE_READ|WRITE|DELETE, which we keep.
    if FileExt::try_lock_exclusive(&file)? {
        Ok(Some(InstanceLock { file }))
    } else {
        Ok(None)
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_acquire_fails_until_drop() {
        let t = tempfile::tempdir().unwrap();
        let a = try_acquire(t.path()).unwrap();
        assert!(a.is_some());
        assert!(try_acquire(t.path()).unwrap().is_none());
        drop(a);
        assert!(try_acquire(t.path()).unwrap().is_some());
    }
}
