//! WS2: the switch journal's runtime append works under the daemon's real
//! seccomp filter, on a descriptor that carries `O_DSYNC`.
//!
//! A seccomp filter cannot be removed from a process, so the work runs in a
//! child copy of this test binary. The child prepares the journal exactly as
//! startup does (state dir, lock, compaction, open, directory fsync), installs
//! the daemon filter in seccomp-only mode (no privileges), proves the filter
//! is active on its thread (`Seccomp: 2`), checks the flags on the journal
//! descriptor, appends one record and prints a marker. A killed child
//! (SIGSYS) or a refused write fails the parent.
//!
//! A second child is the negative control: after the same filter it calls
//! `fsync(2)`, which the allowlist omits, and must be killed with SIGSYS. That
//! shows the filter is enforcing, not permissive, and why journal durability
//! rests on `O_DSYNC` writes rather than a runtime `fsync`.
//!
//! What this proves: the append path needs no syscall outside the allowlist,
//! and every append is an `O_DSYNC` write (synchronous data integrity, POSIX).
//! It does not prove power-loss durability of the storage device.

use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Output};

use super::*;
use crate::sandbox::{Sandbox, SandboxConfig, UnixSandbox};

const CHILD_ENV: &str = "GG_CORE_JOURNAL_SECCOMP_CHILD";
const MODE_ENV: &str = "GG_CORE_JOURNAL_SECCOMP_MODE";
const MARKER: &str = "SECCOMP_JOURNAL_APPEND_OK";
const ACTIVE: &str = "SECCOMP_FILTER_ACTIVE";
const SURVIVED: &str = "SECCOMP_FSYNC_SURVIVED";
const APPEND_TEST: &str = "journal_appends_under_the_daemon_seccomp_filter";
const DENY_TEST: &str = "daemon_seccomp_filter_kills_a_runtime_fsync";

fn record() -> PersistedRecord {
    PersistedRecord::tombstone("5".repeat(64))
}

/// The daemon's Linux default (`GG_CORE_SANDBOX` unset → seccomp mode), as
/// built by `sandbox_boot::daemon_sandbox_config` in the binary crate.
fn daemon_seccomp_config() -> SandboxConfig {
    SandboxConfig {
        max_cpu_time_ms: 0,
        cgroup_enabled: false,
        gpu_enabled: false,
        ..SandboxConfig::default()
    }
}

/// Install the filter and require the kernel to report filter mode (2).
fn install_filter() {
    let applied = UnixSandbox::new(daemon_seccomp_config()).apply();
    assert!(
        applied.success,
        "seccomp not installed: {:?}",
        applied.error
    );
    let status = std::fs::read_to_string("/proc/thread-self/status").expect("thread status");
    let mode = status.lines().find(|l| l.starts_with("Seccomp:"));
    assert_eq!(
        mode.map(str::split_whitespace).and_then(|mut f| f.nth(1)),
        Some("2"),
        "filter not active on this thread: {mode:?}"
    );
    println!("{ACTIVE}");
}

/// Child side: startup preparation, then the filter, then one append.
fn append_child(base: &Path) {
    let dir = ensure_dir(base).expect("state dir");
    let lock = acquire_lock(&dir).expect("lock");
    compact(&dir, &[]).expect("compact");
    let mut journal = JournalFile::open(&dir, lock).expect("open");
    install_filter();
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

/// Negative-control child: a runtime fsync must be fatal under the filter.
fn deny_child(base: &Path) {
    let dir = ensure_dir(base).expect("state dir");
    let lock = acquire_lock(&dir).expect("lock");
    compact(&dir, &[]).expect("compact");
    let journal = JournalFile::open(&dir, lock).expect("open");
    install_filter();
    // SAFETY: raw fsync on an owned descriptor; the filter should kill us.
    unsafe { libc::syscall(libc::SYS_fsync, journal.file.as_raw_fd()) };
    println!("{SURVIVED}");
}

/// Run `test` in a filtered child copy of this binary. The name is a substring
/// filter (libtest names carry the module path, so `--exact` would match none).
fn run_child(test: &str, base: &Path) -> Output {
    Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, base)
        .env(MODE_ENV, test)
        .output()
        .expect("spawn child")
}

/// The child's mode when this process is a filtered child, else `None`.
fn child_mode() -> Option<(String, std::ffi::OsString)> {
    let base = std::env::var_os(CHILD_ENV)?;
    Some((std::env::var(MODE_ENV).unwrap_or_default(), base))
}

#[test]
fn journal_appends_under_the_daemon_seccomp_filter() {
    if let Some((mode, base)) = child_mode() {
        if mode == APPEND_TEST {
            append_child(Path::new(&base));
        }
        return;
    }
    let base = tempfile::tempdir().expect("tempdir");
    let output = run_child(APPEND_TEST, base.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(ACTIVE) && stdout.contains(MARKER),
        "child failed: {:?}\nstdout: {stdout}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    println!("parent: child reported {ACTIVE} and {MARKER}");
    let loaded = read_journal(&base.path().join(STATE_DIR)).expect("read back");
    assert_eq!(loaded.records, vec![record()], "the append persisted");
}

#[test]
fn daemon_seccomp_filter_kills_a_runtime_fsync() {
    if let Some((mode, base)) = child_mode() {
        if mode == DENY_TEST {
            deny_child(Path::new(&base));
        }
        return;
    }
    let base = tempfile::tempdir().expect("tempdir");
    let output = run_child(DENY_TEST, base.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(ACTIVE) && !stdout.contains(SURVIVED),
        "negative control did not run as designed: {:?}\nstdout: {stdout}",
        output.status
    );
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGSYS),
        "fsync under the filter must be killed by SIGSYS, got {:?}",
        output.status
    );
    println!("parent: runtime fsync under the filter was killed by SIGSYS");
}
