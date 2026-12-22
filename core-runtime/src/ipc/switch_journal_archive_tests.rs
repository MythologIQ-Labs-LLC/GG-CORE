//! WS2 journal archive: offline only, byte-preserving, never overwrites.

use super::*;
use crate::ipc::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};
use crate::ipc::switch_journal_store::{
    acquire_lock, compact, ensure_dir, read_journal, PersistedRecord, MAX_FILE_BYTES,
};

fn live(id: char) -> PersistedRecord {
    let op = id.to_string().repeat(64);
    let req = ModelSwitchRequest::new(
        op.clone(),
        "a".into(),
        1,
        "models/b.gguf".into(),
        "b".into(),
        30_000,
    );
    let status = ModelSwitchStatusResponse::new(op, "a".into(), "b".into());
    PersistedRecord::live(req, status, Some(1_000))
}

fn seeded(records: &[PersistedRecord]) -> (tempfile::TempDir, PathBuf) {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    compact(&dir, records).unwrap();
    (base, dir)
}

/// Archive once a just-dropped lock is really free. Another test spawning a
/// process can hold a forked copy of the lock descriptor until its `exec`,
/// so the lock may outlive `drop` by a moment.
fn archive_after_release(base: &Path) -> SwitchJournalArchive {
    for _ in 0..200 {
        match archive_switch_journal(base) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other.unwrap(),
        }
    }
    panic!("the journal lock was never released");
}

#[test]
fn no_journal_is_a_no_op() {
    let base = tempfile::tempdir().unwrap();
    let report = archive_switch_journal(base.path()).unwrap();
    assert_eq!(report.archived_to, None);
    assert_eq!((report.records, report.damaged), (None, None));
}

#[test]
fn archive_preserves_bytes_and_the_next_journal_starts_empty() {
    let tomb = PersistedRecord::tombstone("t".repeat(64));
    let (base, dir) = seeded(&[live('a'), tomb]);
    let before = std::fs::read(dir.join(JOURNAL_FILE)).unwrap();
    let report = archive_switch_journal(base.path()).unwrap();
    let archived = report.archived_to.expect("archived");
    assert_eq!(archived.parent(), Some(dir.as_path()));
    assert_eq!(std::fs::read(&archived).unwrap(), before, "byte for byte");
    assert_eq!((report.records, report.damaged), (Some(2), Some(0)));
    assert!(!dir.join(JOURNAL_FILE).exists());
    assert!(read_journal(&dir).unwrap().records.is_empty());
}

#[test]
fn a_running_daemon_lock_refuses_and_leaves_the_journal() {
    let (base, dir) = seeded(&[live('a')]);
    let before = std::fs::read(dir.join(JOURNAL_FILE)).unwrap();
    let held = acquire_lock(&dir).unwrap();
    let err = archive_switch_journal(base.path()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(std::fs::read(dir.join(JOURNAL_FILE)).unwrap(), before);
    drop(held);
    assert!(archive_after_release(base.path()).archived_to.is_some());
}

#[test]
fn an_existing_archive_is_never_overwritten() {
    let (base, dir) = seeded(&[live('a')]);
    let now = unix_now();
    for s in now..now + 3 {
        std::fs::write(archive_path(&dir, s), b"older history").unwrap();
    }
    let err = archive_switch_journal(base.path()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert!(dir.join(JOURNAL_FILE).exists());
    assert_eq!(
        std::fs::read(archive_path(&dir, now)).unwrap(),
        b"older history"
    );
}

/// The state an operator must recover from is archived, not refused.
#[test]
fn an_unreadable_journal_is_still_archived_unchanged() {
    let (base, dir) = seeded(&[]);
    let file = std::fs::File::create(dir.join(JOURNAL_FILE)).unwrap();
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    drop(file);
    let report = archive_switch_journal(base.path()).unwrap();
    let archived = report.archived_to.expect("archived");
    assert_eq!(
        std::fs::metadata(archived).unwrap().len(),
        MAX_FILE_BYTES + 1
    );
    assert_eq!((report.records, report.damaged), (None, None));
}

#[test]
fn a_non_file_journal_path_is_refused() {
    let (base, dir) = seeded(&[]);
    std::fs::remove_file(dir.join(JOURNAL_FILE)).unwrap();
    std::fs::create_dir(dir.join(JOURNAL_FILE)).unwrap();
    let err = archive_switch_journal(base.path()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}
