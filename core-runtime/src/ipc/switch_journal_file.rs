//! The cold-switch journal's append handle (sidecar of
//! `switch_journal_store.rs`; see its module docs for the syscall budget).

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use super::{encode_line, os, PersistedRecord, JOURNAL_FILE, MAX_LINE_BYTES};

/// The append-only handle plus the exclusive lock, opened before the
/// sandbox. Nothing is written without the lock: it travels with the file.
pub(in crate::ipc) struct JournalFile {
    pub(super) file: File,
    pub(super) _lock: File,
    /// A write failed, so the tail may be torn: nothing more is appended
    /// until the next startup reads, salvages and compacts the journal.
    pub(super) torn: bool,
}

impl JournalFile {
    pub(in crate::ipc) fn open(dir: &Path, lock: File) -> io::Result<Self> {
        let mut options = os::private_options();
        options.append(true).create(true);
        os::durable_append_flags(&mut options);
        let file = options.open(dir.join(JOURNAL_FILE))?;
        os::check_private_file(&file)?;
        // A newly created journal's entry must be durable before the first
        // O_DSYNC append (which persists data and size, not the entry).
        os::sync_dir(dir)?;
        let (_lock, torn) = (lock, false);
        Ok(Self { file, _lock, torn })
    }

    /// One `write` of one whole line; durable on return.
    ///
    /// Refused without writing: a line longer than the reader accepts (JSON
    /// escaping can expand a request that passed validation, and the reader
    /// rejects the whole journal over one such line), and every append after
    /// a failed write. A partial write leaves a torn tail; appending to it
    /// would fuse the next record into one damaged line and lose its ID. The
    /// lock stays held, so no other process can append either.
    pub(in crate::ipc) fn append(&mut self, record: &PersistedRecord) -> io::Result<()> {
        let line = encode_line(record)?;
        if line.len() > MAX_LINE_BYTES + 1 {
            return Err(refused("switch record exceeds the journal line bound"));
        }
        if self.torn {
            return Err(refused("switch journal disabled after a failed append"));
        }
        let written = self.file.write_all(line.as_bytes());
        self.torn = written.is_err();
        written
    }
}

fn refused(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}
