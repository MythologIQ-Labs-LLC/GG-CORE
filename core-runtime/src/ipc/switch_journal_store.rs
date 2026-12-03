//! Durable, integrity-checked file for the cold-switch journal (WS2).
//!
//! Location: `<base_path>/state/switch-journal.log`, in an owner-only
//! directory beside the model roots (never a network path; the model loader
//! cannot read it). One record per line, `<sha256-hex> <json>\n`; the
//! digest covers exactly the JSON bytes.
//!
//! **Trust boundary.** The per-line SHA-256 detects *accidental* corruption
//! and torn writes only. It is not authentication: anyone who can write the
//! state directory can recompute it and forge records. The trust boundary is
//! the OS ownership and permissions of the state directory, exactly as for
//! the model files: Unix requires `0700`/`0600` owned by the daemon's euid
//! (checked with `fstat` on the opened descriptors); Windows creates the
//! directory with a protected, owner-only DACL.
//!
//! **Syscall budget.** The Linux daemon's seccomp allowlist has no `mkdir`,
//! `rename`, `fsync`/`fdatasync` or `flock`. All of those run once at
//! startup, *before* the sandbox is applied: the directory is created, the
//! exclusive lock is taken (and then held for the daemon's lifetime), the
//! journal is compacted by temp file + fsync + rename + directory fsync, and
//! the append handle is opened. Afterwards a record is one `write` on the
//! already-open `O_APPEND | O_DSYNC` handle (`FILE_FLAG_WRITE_THROUGH` on
//! Windows), durable when `write` returns.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};

pub(super) const STATE_DIR: &str = "state";
pub(super) const JOURNAL_FILE: &str = "switch-journal.log";
const TEMP_FILE: &str = "switch-journal.log.tmp";
const LOCK_FILE: &str = "switch-journal.lock";
const FORMAT_VERSION: u8 = 1;

#[path = "switch_journal_read.rs"]
mod read;
#[cfg(test)]
pub(super) use read::MAX_FILE_BYTES;
pub(super) use read::{read_journal, MAX_LINE_BYTES};

#[path = "switch_journal_store_os.rs"]
mod os;

/// One persisted journal entry. Without `request`/`status` it is a
/// tombstone: the operation ID stays consumed, its outcome is gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct PersistedRecord {
    pub(super) v: u8,
    pub(super) operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) request: Option<ModelSwitchRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) status: Option<ModelSwitchStatusResponse>,
    /// Wall-clock completion (Unix seconds); absent while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) finished_unix_s: Option<u64>,
}

impl PersistedRecord {
    pub(super) fn live(
        request: ModelSwitchRequest,
        status: ModelSwitchStatusResponse,
        finished_unix_s: Option<u64>,
    ) -> Self {
        Self {
            v: FORMAT_VERSION,
            operation_id: request.operation_id.clone(),
            request: Some(request),
            status: Some(status),
            finished_unix_s,
        }
    }

    pub(super) fn tombstone(operation_id: String) -> Self {
        Self {
            v: FORMAT_VERSION,
            operation_id,
            request: None,
            status: None,
            finished_unix_s: None,
        }
    }

    pub(super) fn is_tombstone(&self) -> bool {
        self.request.is_none() || self.status.is_none()
    }
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// `<sha256-hex> <json>\n` over the record's canonical (serde) JSON bytes.
pub(super) fn encode_line(record: &PersistedRecord) -> io::Result<String> {
    let body = serde_json::to_string(record).map_err(io::Error::other)?;
    Ok(format!("{} {body}\n", digest(body.as_bytes())))
}

/// Verify one line's digest, then parse it. Never echoes line content.
pub(super) fn decode_line(line: &str) -> Result<PersistedRecord, &'static str> {
    if line.len() > MAX_LINE_BYTES {
        return Err("oversize record");
    }
    let (sha, body) = line.split_once(' ').ok_or("malformed record")?;
    if sha.len() != 64 || digest(body.as_bytes()) != sha {
        return Err("sha256 mismatch");
    }
    let record: PersistedRecord = serde_json::from_str(body).map_err(|_| "unparseable record")?;
    if record.v != FORMAT_VERSION {
        return Err("unsupported record version");
    }
    Ok(record)
}

/// The first `"operation_id":"<64 lowercase hex>"` in a damaged line, so a
/// record that failed its digest can keep its ID consumed. Bounded: the
/// line is already capped at `MAX_LINE_BYTES`.
pub(super) fn salvage_operation_id(line: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"\"operation_id\":\"";
    let start = line.windows(KEY.len()).position(|w| w == KEY)? + KEY.len();
    let id = line.get(start..start + 64)?;
    let closed = line.get(start + 64) == Some(&b'"');
    let hex = id
        .iter()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
    (closed && hex).then(|| String::from_utf8_lossy(id).into_owned())
}

/// `<base>/state`: created owner-only if missing; a symlink, a non-directory
/// or (Unix) a group/world-writable or foreign-owned directory is refused.
pub(super) fn ensure_dir(base: &Path) -> io::Result<PathBuf> {
    let dir = base.join(STATE_DIR);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "switch state path exists and is not a real directory",
            ))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            os::create_private_dir(&dir)?;
            os::sync_dir(base)?;
        }
        Err(e) => return Err(e),
    }
    os::check_private_dir(&dir)?;
    Ok(dir)
}

/// Take the exclusive journal lock (startup only; held for the daemon's
/// lifetime by the returned handle). Another holder is an error.
pub(super) fn acquire_lock(dir: &Path) -> io::Result<File> {
    let mut options = os::private_options();
    options.read(true).write(true).create(true).truncate(false);
    let file = options.open(dir.join(LOCK_FILE))?;
    os::check_private_file(&file)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "another process holds the switch journal lock",
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Atomically replace the journal with `records` (startup, pre-sandbox):
/// temp file in the same directory, fsync it, rename over the journal,
/// then fsync the directory (Unix) or rename write-through (Windows).
pub(super) fn compact(dir: &Path, records: &[PersistedRecord]) -> io::Result<()> {
    let tmp = dir.join(TEMP_FILE);
    if let Err(e) = std::fs::remove_file(&tmp) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
    }
    let mut file = os::private_options()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    for record in records {
        file.write_all(encode_line(record)?.as_bytes())?;
    }
    file.sync_all()?;
    drop(file);
    os::rename_durable(&tmp, &dir.join(JOURNAL_FILE))?;
    os::sync_dir(dir)
}

/// Durably rename `from` to `to` inside `dir` (pre-sandbox or offline
/// maintenance only: rename and fsync are outside the seccomp allowlist).
pub(super) fn rename_durable_in(dir: &Path, from: &Path, to: &Path) -> io::Result<()> {
    os::rename_durable(from, to)?;
    os::sync_dir(dir)
}

/// The append-only handle plus the exclusive lock, opened before the
/// sandbox. Nothing is written without the lock: it travels with the file.
pub(super) struct JournalFile {
    file: File,
    _lock: File,
}

impl JournalFile {
    pub(super) fn open(dir: &Path, lock: File) -> io::Result<Self> {
        let mut options = os::private_options();
        options.append(true).create(true);
        os::durable_append_flags(&mut options);
        let file = options.open(dir.join(JOURNAL_FILE))?;
        os::check_private_file(&file)?;
        // A newly created journal's entry must be durable before the first
        // O_DSYNC append (which persists data and size, not the entry).
        os::sync_dir(dir)?;
        Ok(Self { file, _lock: lock })
    }

    /// One `write` of one whole line; durable on return (see module docs).
    pub(super) fn append(&mut self, record: &PersistedRecord) -> io::Result<()> {
        self.file.write_all(encode_line(record)?.as_bytes())
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[path = "switch_journal_seccomp_tests.rs"]
mod seccomp_tests;

#[cfg(test)]
#[path = "switch_journal_store_tests.rs"]
mod tests;
