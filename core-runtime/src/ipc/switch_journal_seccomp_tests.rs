//! WS2: the switch journal's runtime append works under the daemon's real
//! seccomp filter, on a descriptor that carries `O_DSYNC`.
//!
//! A seccomp filter cannot be removed from a process, so the work runs in a
//! child copy of this test binary. The child prepares the journal exactly as
//! startup does (state dir, lock, compaction, open, directory fsync), installs
//! the daemon filter in seccomp-only mode (no privileges), checks the flags on
//! the journal descriptor, appends one record and prints a marker. A killed
//! child (SIGSYS) or a refused write fails the parent.
//!
//! What this proves: the append path needs no syscall outside the allowlist,
//! and every append is an `O_DSYNC` write (synchronous data integrity, POSIX).
//! It does not prove power-loss durability of the storage device.

use std::os::fd::AsRawFd;
use std::process::Command;

use super::*;
use crate::sandbox::{Sandbox, SandboxConfig, UnixSandbox};

const CHILD_ENV: &str = "GG_CORE_JOURNAL_SECCOMP_CHILD";
const MARKER: &str = "SECCOMP_JOURNAL_APPEND_OK";
const TEST_NAME: &str = "journal_appends_under_the_daemon_seccomp_filter";

fn record() -> PersistedRecord {
    PersistedRecord::tombstone("5".repeat(64))
}

/// Child side: startup preparation, then the filter, then one append.
fn child(base: &Path) {
    let dir = ensure_dir(base).expect("state dir");
    let lock = acquire_lock(&dir).expect("lock");
    compact(&dir, &[]).expect("compact");
    let mut journal = JournalFile::open(&dir, lock).expect("open");
    let config = SandboxConfig {
        enabled: true,
        cgroup_enabled: false,
        ..SandboxConfig::default()
    };
    let applied = UnixSandbox::new(config).apply();
    assert!(
        applied.success,
        "seccomp not installed: {:?}",
        applied.error
    );
    // SAFETY: F_GETFL on a descriptor this process owns; fcntl is allowed.
    let flags = unsafe { libc::fcntl(journal.file.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0, "fcntl failed under the filter");
    assert_eq!(
        flags & libc::O_DSYNC,
        libc::O_DSYNC,
        "append fd lacks O_DSYNC"
    );
    journal.append(&record()).expect("append under seccomp");
    println!("{MARKER}");
}

#[test]
fn journal_appends_under_the_daemon_seccomp_filter() {
    if let Some(base) = std::env::var_os(CHILD_ENV) {
        child(Path::new(&base));
        return;
    }
    let base = tempfile::tempdir().expect("tempdir");
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args([TEST_NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, base.path())
        .output()
        .expect("spawn child");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(MARKER),
        "child failed: {:?}\nstdout: {stdout}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let loaded = read_journal(&base.path().join(STATE_DIR)).expect("read back");
    assert_eq!(loaded.records, vec![record()], "the append persisted");
}
