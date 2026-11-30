//! WS2: line integrity, file bounds and the append/compact round trip.

use super::*;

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

#[test]
fn reading_skips_rejected_lines_and_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let good = encode_line(&live('a')).unwrap();
    let bad = encode_line(&live('b')).unwrap().replace("30000", "30001");
    let also_good = encode_line(&live('c')).unwrap();
    let torn = &also_good[..also_good.len() / 2]; // a crash mid-append
    let body = format!("{good}{bad}{also_good}{torn}");
    std::fs::write(dir.path().join(JOURNAL_FILE), body).unwrap();
    let loaded = read_journal(dir.path()).unwrap();
    assert_eq!(loaded.rejected, 2);
    let ids: Vec<_> = loaded
        .records
        .iter()
        .map(|r| r.operation_id.clone())
        .collect();
    assert_eq!(ids, vec!["a".repeat(64), "c".repeat(64)]);
}

#[test]
fn missing_file_is_empty_and_oversize_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let empty = read_journal(dir.path()).unwrap();
    assert!(empty.records.is_empty() && empty.rejected == 0);
    let file = std::fs::File::create(dir.path().join(JOURNAL_FILE)).unwrap();
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    assert!(read_journal(dir.path()).is_err());
}

#[test]
fn compact_then_append_round_trips() {
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    assert_eq!(dir, base.path().join(STATE_DIR));
    compact(
        &dir,
        &[live('a'), PersistedRecord::tombstone("b".repeat(64))],
    )
    .unwrap();
    let mut file = JournalFile::open(&dir).unwrap();
    file.append(&live('c')).unwrap();
    drop(file);
    let loaded = read_journal(&dir).unwrap();
    assert_eq!(loaded.rejected, 0);
    assert_eq!(loaded.records.len(), 3);
    assert!(loaded.records[1].is_tombstone());
    assert_eq!(loaded.records[2], live('c'));
    // A second compaction replaces, never appends to, the old file.
    compact(&dir, &[live('d')]).unwrap();
    assert_eq!(read_journal(&dir).unwrap().records, vec![live('d')]);
}

#[test]
fn state_path_that_is_not_a_directory_is_refused() {
    let base = tempfile::tempdir().unwrap();
    std::fs::write(base.path().join(STATE_DIR), b"not a directory").unwrap();
    assert!(ensure_dir(base.path()).is_err());
}

#[cfg(unix)]
#[test]
fn state_dir_and_journal_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let base = tempfile::tempdir().unwrap();
    let dir = ensure_dir(base.path()).unwrap();
    compact(&dir, &[live('a')]).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join(JOURNAL_FILE)), 0o600);
}
