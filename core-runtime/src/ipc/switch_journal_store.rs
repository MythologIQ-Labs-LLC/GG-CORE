//! Durable, integrity-checked file for the cold-switch journal (WS2).
//!
//! Location: `<base_path>/state/switch-journal.log`, an owner-only directory
//! beside the model roots (never a network path; the model loader cannot
//! read it). One record per line, `<sha256-hex> <json>\n`; the digest covers
//! exactly the JSON bytes. A line that fails its digest is skipped with a
//! security warning. SHA-256 detects corruption and torn writes; it is not
//! authentication, since anyone able to write the file can recompute it.
//!
//! Syscall budget: the Linux daemon's seccomp allowlist has no `mkdir`,
//! `rename` or `fsync`. All of those run once at startup, *before* the
//! sandbox is applied: the directory is created, the journal is compacted by
//! temp file + fsync + rename, and the append handle is opened. Afterwards a
//! record is one `write` on a handle opened `O_APPEND | O_DSYNC`
//! (`FILE_FLAG_WRITE_THROUGH` on Windows), durable when `write` returns.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};

pub(super) const STATE_DIR: &str = "state";
pub(super) const JOURNAL_FILE: &str = "switch-journal.log";
const TEMP_FILE: &str = "switch-journal.log.tmp";
const FORMAT_VERSION: u8 = 1;
/// A larger file is refused, not truncated: switching becomes unavailable.
pub(super) const MAX_FILE_BYTES: u64 = 4 << 20;
const MAX_LINE_BYTES: usize = 16 << 10;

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

/// Integrity-checked records in file order, and how many lines failed.
pub(super) struct Loaded {
    pub(super) records: Vec<PersistedRecord>,
    pub(super) rejected: usize,
}

/// Read the journal (startup only). A missing file is an empty journal; a
/// symlink, non-file or oversize file is an error (store unavailable).
pub(super) fn read_journal(dir: &Path) -> io::Result<Loaded> {
    let path = dir.join(JOURNAL_FILE);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_file() && meta.len() <= MAX_FILE_BYTES => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "switch journal is not a regular file within the size bound",
            ))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(parse_lines(&[])),
        Err(e) => return Err(e),
    }
    Ok(parse_lines(&std::fs::read(&path)?))
}

/// Verify every non-empty line; a failing line is counted and skipped.
fn parse_lines(bytes: &[u8]) -> Loaded {
    let mut loaded = Loaded {
        records: Vec::new(),
        rejected: 0,
    };
    let lines = bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty());
    for (index, line) in lines.enumerate() {
        match std::str::from_utf8(line)
            .map_err(|_| "not utf-8")
            .and_then(decode_line)
        {
            Ok(record) => loaded.records.push(record),
            Err(reason) => {
                loaded.rejected += 1;
                tracing::warn!(
                    target: "gg_core::security",
                    line = index + 1,
                    reason,
                    "switch journal record failed integrity; skipped"
                );
            }
        }
    }
    loaded
}

/// `<base>/state`, created owner-only if missing; a symlink is refused.
pub(super) fn ensure_dir(base: &Path) -> io::Result<PathBuf> {
    let dir = base.join(STATE_DIR);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(dir),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "switch state path exists and is not a real directory",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            create_private_dir(&dir)?;
            Ok(dir)
        }
        Err(e) => Err(e),
    }
}

/// Atomically replace the journal with `records` (startup, pre-sandbox).
pub(super) fn compact(dir: &Path, records: &[PersistedRecord]) -> io::Result<()> {
    let tmp = dir.join(TEMP_FILE);
    if let Err(e) = std::fs::remove_file(&tmp) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
    }
    let mut file = private_options().write(true).create_new(true).open(&tmp)?;
    for record in records {
        file.write_all(encode_line(record)?.as_bytes())?;
    }
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, dir.join(JOURNAL_FILE))?;
    sync_dir(dir);
    Ok(())
}

/// The append-only handle, opened before the sandbox.
pub(super) struct JournalFile {
    file: File,
}

impl JournalFile {
    pub(super) fn open(dir: &Path) -> io::Result<Self> {
        let mut options = private_options();
        options.append(true).create(true);
        durable_append_flags(&mut options);
        let file = options.open(dir.join(JOURNAL_FILE))?;
        Ok(Self { file })
    }

    /// One `write` of one whole line; durable on return (see module docs).
    pub(super) fn append(&mut self, record: &PersistedRecord) -> io::Result<()> {
        self.file.write_all(encode_line(record)?.as_bytes())
    }
}

#[path = "switch_journal_store_os.rs"]
mod os;
use os::{create_private_dir, durable_append_flags, private_options, sync_dir};

#[cfg(test)]
#[path = "switch_journal_store_tests.rs"]
mod tests;
