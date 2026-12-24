//! Bounded startup read of the switch journal (sidecar of
//! `switch_journal_store.rs`). Never panics and never allocates without a
//! bound: the file, each line and the line count are capped, and any
//! over-cap condition fails closed (switching refused), never truncates.
//!
//! - A complete line that fails its digest keeps its operation ID consumed
//!   when the ID can be recovered; otherwise the read fails closed until an
//!   explicit operator decision. Both log a `gg_core::security` warning.
//! - An incomplete final line (no trailing newline: a crash mid-append) is
//!   ignored with a warning and treated as not written. Its switch never
//!   started: an admission is durable before any model mutation.

use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use super::super::switch_journal::MAX_CONSUMED_IDS;
use super::{decode_line, os, salvage_operation_id, PersistedRecord, JOURNAL_FILE};

/// Longest accepted line, newline excluded.
pub(in crate::ipc) const MAX_LINE_BYTES: usize = 16 << 10;
/// Most lines one daemon lifetime can leave: a compacted journal (at most
/// one line per consumed ID) plus two appends per new admission.
const MAX_LINES: usize = 4 * MAX_CONSUMED_IDS;
/// Largest accepted journal file.
pub(in crate::ipc) const MAX_FILE_BYTES: u64 = 16 << 20;

/// Integrity-checked records in file order, the IDs salvaged from damaged
/// lines (kept consumed), and whether a torn final line was ignored.
#[derive(Default)]
pub(in crate::ipc) struct Loaded {
    pub(in crate::ipc) records: Vec<PersistedRecord>,
    pub(in crate::ipc) salvaged: Vec<String>,
    pub(in crate::ipc) torn_tail: bool,
}

fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

/// Read the journal (startup only). A missing file is an empty journal.
/// The file is opened without following symlinks and checked on its
/// descriptor (regular file; Unix: `0600`-style, owned by the euid).
pub(in crate::ipc) fn read_journal(dir: &Path) -> io::Result<Loaded> {
    let mut options = os::private_options();
    options.read(true);
    let file = match options.open(dir.join(JOURNAL_FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Loaded::default()),
        Err(e) => return Err(e),
    };
    os::check_private_file(&file)?;
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Err(refused("switch journal exceeds its size bound"));
    }
    parse(&mut BufReader::new(file.take(MAX_FILE_BYTES)))
}

fn parse<R: BufRead>(reader: &mut R) -> io::Result<Loaded> {
    let (mut loaded, mut buf) = (Loaded::default(), Vec::new());
    for index in 1.. {
        buf.clear();
        let limit = MAX_LINE_BYTES as u64 + 1; // the content plus its newline
        if (&mut *reader).take(limit).read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if index > MAX_LINES {
            return Err(refused("switch journal holds more records than its bound"));
        }
        match buf.pop() {
            Some(b'\n') => classify(&buf, index, &mut loaded)?,
            _ if buf.len() >= MAX_LINE_BYTES => {
                return Err(refused("switch journal line exceeds its length bound"))
            }
            _ => {
                tracing::warn!(
                    target: "gg_core::security",
                    line = index,
                    "switch journal ends in an incomplete record; treated as not written"
                );
                loaded.torn_tail = true;
                break;
            }
        }
    }
    Ok(loaded)
}

/// One complete line: a verified record, a salvaged ID, or fail closed.
fn classify(line: &[u8], index: usize, loaded: &mut Loaded) -> io::Result<()> {
    let decoded = std::str::from_utf8(line)
        .map_err(|_| "not utf-8")
        .and_then(decode_line);
    let reason = match decoded {
        Ok(record) => {
            loaded.records.push(record);
            return Ok(());
        }
        Err(reason) => reason,
    };
    let Some(id) = salvage_operation_id(line) else {
        tracing::warn!(
            target: "gg_core::security",
            line = index,
            reason,
            "switch journal record failed integrity and its operation ID is unrecoverable; \
             switching refused until an operator decides"
        );
        return Err(refused(
            "switch journal record failed integrity and its operation ID is unrecoverable",
        ));
    };
    tracing::warn!(
        target: "gg_core::security",
        line = index,
        reason,
        "switch journal record failed integrity; its operation ID stays consumed"
    );
    loaded.salvaged.push(id);
    Ok(())
}
