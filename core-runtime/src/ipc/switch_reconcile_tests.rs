//! WS2: the switch journal across a daemon restart. Each "restart" drops
//! the journal (closing its file) and restores a fresh one from the same
//! base path, exactly as the daemon does at startup.

use std::path::Path;

use super::*;
use crate::ipc::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};
use crate::ipc::switch_journal::Admission;
use crate::models::transition::{SwitchOutcome, TargetProfile};

fn request(id: &str, to: &str) -> ModelSwitchRequest {
    ModelSwitchRequest::new(
        id.into(),
        "a".into(),
        1,
        format!("models/{to}"),
        to.into(),
        30_000,
    )
}

fn op(n: usize) -> String {
    format!("{n:064x}")
}

fn restored(base: &Path) -> SwitchJournal {
    let journal = SwitchJournal::default();
    restore_into(&journal, base);
    journal
}

/// A refused operation that finished `age_s` seconds ago.
fn finished(id: &str, age_s: u64) -> PersistedRecord {
    let req = request(id, "b.gguf");
    let mut status = ModelSwitchStatusResponse::new(id.into(), "a".into(), "b.gguf".into());
    status.phase = ModelSwitchPhase::Refused;
    PersistedRecord::live(req, status, Some(unix_now() - age_s))
}

fn seed(base: &Path, records: &[PersistedRecord]) {
    let dir = store::ensure_dir(base).unwrap();
    store::compact(&dir, records).unwrap();
}

#[test]
fn completed_status_round_trips_across_restart() {
    let base = tempfile::tempdir().unwrap();
    let req = request(&op(1), "e.onnx");
    let before = {
        let journal = restored(base.path());
        assert!(matches!(journal.reserve(req.clone()), Admission::New));
        let target = TargetProfile {
            backend: Some(crate::models::lifecycle::ModelBackend::Onnx),
            capabilities: vec![crate::engine::InferenceCapability::Embedding],
        };
        let (from_handle, to_handle, release_ms, load_ms) = (1, 2, 3, 4);
        let outcome = SwitchOutcome::Switched {
            from_handle,
            to_handle,
            release_ms,
            load_ms,
            target,
        };
        journal.complete(&req.operation_id, outcome);
        journal.status(&req.operation_id).unwrap()
    };
    let journal = restored(base.path());
    let after = journal
        .status(&req.operation_id)
        .expect("persisted, not 404");
    assert_eq!(after, before);
    assert_eq!(after.phase, ModelSwitchPhase::LoadedUnverified);
    assert_eq!(after.to_backend.as_deref(), Some("onnx"));
    assert!(matches!(journal.reserve(req), Admission::Repeat(s) if s == before));
}

#[test]
fn a_tampered_record_is_rejected_its_id_kept_and_others_survive() {
    let base = tempfile::tempdir().unwrap();
    seed(base.path(), &[finished(&op(1), 5), finished(&op(2), 5)]);
    let path = base.path().join(store::STATE_DIR).join(store::JOURNAL_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    lines[1] = lines[1].replace("\"refused\"", "\"loaded_unverified\"");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let journal = restored(base.path());
    assert!(journal.status(&op(1)).is_some());
    assert_eq!(
        journal.status(&op(2)),
        None,
        "a forged outcome is never served"
    );
    let reused = journal.reserve(request(&op(2), "b.gguf"));
    assert!(
        matches!(reused, Admission::Expired),
        "its ID stays consumed"
    );
}

#[test]
fn interrupted_operation_reads_unknown_and_is_never_re_executed() {
    let base = tempfile::tempdir().unwrap();
    let req = request(&op(7), "b.gguf");
    {
        let journal = restored(base.path());
        assert!(matches!(journal.reserve(req.clone()), Admission::New));
    } // the daemon dies mid-switch
    let journal = restored(base.path());
    let status = journal.status(&req.operation_id).unwrap();
    assert_eq!(status.phase, ModelSwitchPhase::Unknown);
    assert_eq!(status.detail.as_deref(), Some(INTERRUPTED));
    assert!(!status.ready && status.to_handle.is_none());
    let Admission::Repeat(again) = journal.reserve(req) else {
        panic!("an interrupted operation must never be admitted again");
    };
    assert_eq!(again.phase, ModelSwitchPhase::Unknown);
    assert_eq!(
        crate::cli::models_switch_cmd::phase_exit_code(again.phase),
        7
    );
}

#[test]
fn tombstones_survive_every_later_restart() {
    let base = tempfile::tempdir().unwrap();
    let ttl = COMPLETED_TTL.as_secs();
    seed(
        base.path(),
        &[PersistedRecord::tombstone(op(1)), finished(&op(2), ttl + 1)],
    );
    for _restart in 0..2 {
        let journal = restored(base.path());
        for id in [op(1), op(2)] {
            assert_eq!(journal.status(&id), None);
            assert!(matches!(
                journal.reserve(request(&id, "b.gguf")),
                Admission::Expired
            ));
            assert!(matches!(
                journal.reserve(request(&id, "c.gguf")),
                Admission::Expired
            ));
        }
    }
}

#[test]
fn ttl_is_measured_across_the_restart() {
    let base = tempfile::tempdir().unwrap();
    let ttl = COMPLETED_TTL.as_secs();
    seed(
        base.path(),
        &[finished(&op(1), ttl - 30), finished(&op(2), ttl + 30)],
    );
    let journal = restored(base.path());
    assert!(journal.status(&op(1)).is_some(), "still inside its TTL");
    assert_eq!(
        journal.status(&op(2)),
        None,
        "expired while the daemon was down"
    );
    assert!(matches!(
        journal.reserve(request(&op(2), "b.gguf")),
        Admission::Expired
    ));
}

#[test]
fn capacity_is_kept_across_restart() {
    let base = tempfile::tempdir().unwrap();
    let records: Vec<_> = (0..=MAX_RECORDS)
        .map(|n| finished(&op(n), 100 + n as u64))
        .collect();
    seed(base.path(), &records);
    let journal = restored(base.path());
    assert!(matches!(
        journal.reserve(request(&op(999), "b.gguf")),
        Admission::Capacity
    ));
    // The oldest excess outcome was dropped, but its ID stays consumed.
    let oldest = op(MAX_RECORDS);
    assert_eq!(journal.status(&oldest), None);
    assert!(matches!(
        journal.reserve(request(&oldest, "b.gguf")),
        Admission::Expired
    ));
    assert!(journal.status(&op(0)).is_some());
}

#[test]
fn an_unrestorable_state_dir_refuses_new_switches() {
    let base = tempfile::tempdir().unwrap();
    std::fs::write(base.path().join(store::STATE_DIR), b"not a directory").unwrap();
    let journal = restored(base.path());
    assert!(matches!(
        journal.reserve(request(&op(1), "b.gguf")),
        Admission::Unavailable(_)
    ));
    assert_eq!(journal.status(&op(1)), None, "nothing was admitted");
}

#[test]
fn fold_keeps_tombstones_final_and_inconsistent_records_consumed() {
    let mut forged = finished(&op(3), 5);
    forged.request.as_mut().unwrap().operation_id = op(4);
    let folded = fold(vec![
        PersistedRecord::tombstone(op(1)),
        finished(&op(1), 5),
        finished(&op(2), 5),
        forged,
        PersistedRecord::tombstone("not-hex".into()),
    ]);
    let get = |id: &str| folded.iter().find(|r| r.operation_id == id).cloned();
    assert!(get(&op(1)).unwrap().is_tombstone(), "a tombstone is final");
    assert!(!get(&op(2)).unwrap().is_tombstone());
    assert!(
        get(&op(3)).unwrap().is_tombstone(),
        "inconsistent: consumed"
    );
    assert_eq!(folded.len(), 3, "an invalid ID is dropped");
}
