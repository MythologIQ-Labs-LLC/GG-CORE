//! WS2: line integrity, file bounds and the append/compact round trip.

use super::*;
use crate::ipc::switch_journal::MAX_CONSUMED_IDS;

fn request(id: char) -> ModelSwitchRequest {
    ModelSwitchRequest::new(
        id.to_string().repeat(64),
        "a".into(),
        1,
        "models/b.gguf".into(),
        "b".into(),
        30_000,
    )
}

fn live(id: char) -> PersistedRecord {
    let req = request(id);
    let status = ModelSwitchStatusResponse::new(req.operation_id.clone(), "a".into(), "b".into());
    PersistedRecord::live(req, status, Some(1_000))
}

#[test]
fn line_round_trips_and_binds_the_digest_to_the_body() {
    let record = live('a');
    let line = encode_line(&record).unwrap();
    assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
    assert_eq!(decode_line(line.trim_end()).unwrap(), record);
    let tombstone = PersistedRecord::tombstone("b".repeat(64));
    assert!(tombstone.is_tombstone());
    let line = encode_line(&tombstone).unwrap();
    assert_eq!(decode_line(line.trim_end()).unwrap(), tombstone);
}

#[test]
fn a_tampered_record_fails_integrity() {
    let line = encode_line(&live('a')).unwrap();
    let tampered = line
        .trim_end()
        .replace("\"to_id\":\"b\"", "\"to_id\":\"x\"");
    assert_ne!(tampered, line.trim_end(), "the edit must hit the body");
    assert_eq!(decode_line(&tampered), Err("sha256 mismatch"));
    assert_eq!(decode_line("no-digest-here"), Err("malformed record"));
    let huge = "a".repeat(MAX_LINE_BYTES + 1);
    assert_eq!(decode_line(&huge), Err("oversize record"));
}

fn write_journal(dir: &Path, body: &str) {
    std::fs::write(dir.join(JOURNAL_FILE), body).unwrap();
}

/// A damaged line keeps its ID consumed; a torn final line is not written.
#[test]
fn damaged_lines_keep_their_ids_and_a_torn_tail_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let good = encode_line(&live('a')).unwrap();
    let bad = encode_line(&live('b')).unwrap().replace("30000", "30001");
    let also_good = encode_line(&live('c')).unwrap();
    let torn = &encode_line(&live('d')).unwrap()[..200]; // a crash mid-append
    write_journal(dir.path(), &format!("{good}{bad}{also_good}{torn}"));
    let loaded = read_journal(dir.path()).unwrap();
    let ids: Vec<_> = loaded
        .records
        .iter()
        .map(|r| r.operation_id.clone())
        .collect();
    assert_eq!(ids, vec!["a".repeat(64), "c".repeat(64)]);
    assert_eq!(
        loaded.salvaged,
        vec!["b".repeat(64)],
        "damaged ID stays consumed"
    );
    assert!(loaded.torn_tail);
}

/// A damaged line whose operation ID cannot be recovered fails closed.
#[test]
fn an_unrecoverable_damaged_line_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let good = encode_line(&live('a')).unwrap();
    let id = "a".repeat(64);
    let hopeless = encode_line(&live('b'))
        .unwrap()
        .replace(&"b".repeat(64), "zz");
    assert!(salvage_operation_id(hopeless.as_bytes()).is_none());
    assert_eq!(salvage_operation_id(good.as_bytes()), Some(id));
    write_journal(dir.path(), &format!("{good}{hopeless}"));
    assert!(read_journal(dir.path()).is_err());
}

#[test]
fn every_over_cap_condition_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let empty = read_journal(dir.path()).unwrap();
    assert!(empty.records.is_empty() && empty.salvaged.is_empty() && !empty.torn_tail);
    write_journal(dir.path(), &format!("{}\n", "x".repeat(MAX_LINE_BYTES + 1)));
    assert!(read_journal(dir.path()).is_err(), "oversize line");
    let line = encode_line(&PersistedRecord::tombstone("e".repeat(64))).unwrap();
    write_journal(dir.path(), &line.repeat(4 * MAX_CONSUMED_IDS + 1));
    assert!(read_journal(dir.path()).is_err(), "too many lines");
    let file = std::fs::File::create(dir.path().join(JOURNAL_FILE)).unwrap();
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    assert!(read_journal(dir.path()).is_err(), "oversize file");
}

#[test]
fn compact_then_append_round_trips() {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    assert_eq!(dir, base.path().join(STATE_DIR));
    let lock = acquire_lock(&dir).unwrap();
    let records = [live('a'), PersistedRecord::tombstone("b".repeat(64))];
    compact(&dir, &records).unwrap();
    let mut file = JournalFile::open(&dir, lock).unwrap();
    file.append(&live('c')).unwrap();
    drop(file);
    let loaded = read_journal(&dir).unwrap();
    assert!(loaded.salvaged.is_empty() && !loaded.torn_tail);
    assert_eq!(loaded.records.len(), 3);
    assert!(loaded.records[1].is_tombstone());
    assert_eq!(loaded.records[2], live('c'));
    // A second compaction replaces, never appends to, the old file.
    compact(&dir, &[live('d')]).unwrap();
    assert_eq!(read_journal(&dir).unwrap().records, vec![live('d')]);
}

/// JSON escaping can expand a request that passed validation past the
/// reader's line bound; such a record is refused and nothing is written.
#[test]
fn a_record_the_reader_would_reject_is_never_appended() {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    let lock = acquire_lock(&dir).unwrap();
    let mut file = JournalFile::open(&dir, lock).unwrap();
    let mut big = live('a');
    big.request.as_mut().unwrap().to_path = "\u{1}".repeat(4000); // 6 bytes each
    assert!(encode_line(&big).unwrap().len() > MAX_LINE_BYTES + 1);
    let refused = file.append(&big).unwrap_err();
    assert!(refused.to_string().contains("line bound"));
    file.append(&live('b')).unwrap(); // not disabled: nothing was written
    drop(file);
    assert_eq!(read_journal(&dir).unwrap().records, vec![live('b')]);
}

/// After a failed write the tail may be torn: every later append is refused.
#[test]
fn a_failed_append_disables_the_journal_file() {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    let _lock = acquire_lock(&dir).unwrap();
    compact(&dir, &[live('a')]).unwrap();
    let file = File::open(dir.join(JOURNAL_FILE)).unwrap(); // read-only: writes fail
    let mut journal = JournalFile {
        file,
        _lock,
        torn: false,
    };
    assert!(journal.append(&live('b')).is_err());
    let after = journal.append(&live('c')).unwrap_err();
    assert!(after.to_string().contains("disabled after a failed append"));
    drop(journal);
    assert_eq!(read_journal(&dir).unwrap().records, vec![live('a')]);
}

/// One exclusive holder at a time; the lock returns when the holder drops.
#[test]
fn the_journal_lock_is_exclusive() {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    let held = acquire_lock(&dir).unwrap();
    let second = acquire_lock(&dir).unwrap_err();
    assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
    drop(held);
    // Another test spawning a process can hold a forked copy of the lock
    // descriptor until its `exec`; allow the release a moment to land.
    let reacquired = (0..200).any(|_| {
        acquire_lock(&dir).is_ok() || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            false
        }
    });
    assert!(reacquired, "the lock returns when the holder drops");
}

#[test]
fn state_path_that_is_not_a_directory_is_refused() {
    let base = tempfile::tempdir().unwrap();
    std::fs::write(base.path().join(STATE_DIR), b"not a directory").unwrap();
    assert!(ensure_dir(base.path()).is_err());
}

#[cfg(unix)]
#[test]
fn state_dir_and_journal_are_owner_only_and_checked_on_open() {
    use std::os::unix::fs::PermissionsExt;
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    compact(&dir, &[live('a')]).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join(JOURNAL_FILE)), 0o600);
    let journal = dir.join(JOURNAL_FILE);
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o622)).unwrap();
    assert!(read_journal(&dir).is_err(), "group/world-writable journal");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(ensure_dir(base.path()).is_err(), "group-writable state dir");
}

#[cfg(unix)]
#[test]
fn a_symlinked_journal_is_never_followed() {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    let elsewhere = base.path().join("elsewhere.log");
    std::fs::write(&elsewhere, encode_line(&live('a')).unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.join(JOURNAL_FILE)).unwrap();
    assert!(read_journal(&dir).is_err());
}
