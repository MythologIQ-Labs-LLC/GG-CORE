//! Offline operator maintenance for the cold-switch journal (WS2, #137).
//!
//! The journal consumes at most `MAX_CONSUMED_IDS` operation IDs and then
//! refuses every new switch (`journal_capacity_exhausted`); it never purges
//! IDs by itself. This is the explicit recovery: with the daemon **stopped**,
//! the operator archives the current journal and the next daemon start opens
//! a new, empty one.
//!
//! Semantics:
//! - **No in-flight operations.** The archive takes the same exclusive lock
//!   the daemon holds for its whole lifetime, so it refuses while any daemon
//!   using this base path is running.
//! - **Authorization** is the OS ownership of the owner-only state directory
//!   (checked exactly as the daemon checks it), plus local shell access.
//! - **History is preserved, never deleted.** The journal is renamed, byte
//!   for byte, to `switch-journal.<unix-seconds>.archive.log` beside it; an
//!   existing archive name is never overwritten.
//! - **Replay boundary.** IDs consumed in an archived journal are no longer
//!   consumed by the new one, and their status reads as unknown to the
//!   daemon. Clients must never reuse an operation ID (they are 256-bit
//!   CSPRNG values); a reused ID after an archive is a new, separately
//!   authenticated switch with its own expected-handle precondition.

use std::io;
use std::path::{Path, PathBuf};

use super::switch_journal::unix_now;
use super::switch_journal_store::{self as store, JOURNAL_FILE};

/// What one archive run did.
#[derive(Debug, PartialEq)]
pub struct SwitchJournalArchive {
    /// The archive file, or `None` when there was no journal to archive.
    pub archived_to: Option<PathBuf>,
    /// Integrity-checked records in the archived journal, when readable.
    pub records: Option<usize>,
    /// Damaged lines whose operation IDs were salvaged, when readable.
    pub damaged: Option<usize>,
}

/// Archive `<base_path>/state/switch-journal.log` (daemon must be stopped).
///
/// An unreadable journal (for example, over its size bound) is still
/// archived unchanged: that is exactly the state an operator must recover
/// from. Its counts are then `None`.
pub fn archive_switch_journal(base_path: &Path) -> io::Result<SwitchJournalArchive> {
    let dir = store::ensure_dir(base_path)?;
    let _lock = store::acquire_lock(&dir).map_err(|e| match e.kind() {
        io::ErrorKind::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "a daemon holds the switch journal lock; stop it before archiving",
        ),
        _ => e,
    })?;
    let journal = dir.join(JOURNAL_FILE);
    match std::fs::symlink_metadata(&journal) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(SwitchJournalArchive {
                archived_to: None,
                records: None,
                damaged: None,
            })
        }
        Err(e) => return Err(e),
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "switch journal path is not a regular file",
            ))
        }
        Ok(_) => {}
    }
    let counts = store::read_journal(&dir).ok();
    let target = archive_path(&dir, unix_now());
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "an archive with this timestamp already exists; retry in a second",
        ));
    }
    store::rename_durable_in(&dir, &journal, &target)?;
    Ok(SwitchJournalArchive {
        archived_to: Some(target),
        records: counts.as_ref().map(|c| c.records.len()),
        damaged: counts.as_ref().map(|c| c.salvaged.len()),
    })
}

fn archive_path(dir: &Path, unix_s: u64) -> PathBuf {
    dir.join(format!("switch-journal.{unix_s}.archive.log"))
}

#[cfg(test)]
#[path = "switch_journal_archive_tests.rs"]
mod tests;
