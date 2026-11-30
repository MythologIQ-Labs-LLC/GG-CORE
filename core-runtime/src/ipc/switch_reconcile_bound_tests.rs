//! WS2 round 2: the consumed-ID bound and the exclusive lock across a
//! restart. Nothing is ever purged or truncated; over the bound, or with
//! another holder, switching fails closed.

use std::path::Path;

use super::*;
use crate::ipc::protocol_switch_types::ModelSwitchRequest;
use crate::ipc::switch_journal::Admission;

fn op(n: usize) -> String {
    format!("{n:064x}")
}

fn request(id: &str) -> ModelSwitchRequest {
    let to = "models/b.gguf".to_string();
    ModelSwitchRequest::new(id.into(), "a".into(), 1, to, "b".into(), 30_000)
}

fn restored(base: &Path) -> SwitchJournal {
    let journal = SwitchJournal::default();
    restore_into(&journal, base);
    journal
}

fn seed_tombstones(base: &Path, count: usize) {
    let dir = store::ensure_dir(base).unwrap();
    let records: Vec<_> = (0..count)
        .map(|n| PersistedRecord::tombstone(op(n)))
        .collect();
    store::compact(&dir, &records).unwrap();
}

/// At the bound a restored journal refuses new IDs (`Exhausted`) and keeps
/// every consumed one; a restart neither purges nor re-admits anything.
#[test]
fn exhausted_journal_stays_exhausted_across_restarts() {
    let base = tempfile::tempdir().unwrap();
    seed_tombstones(base.path(), MAX_CONSUMED_IDS);
    for _restart in 0..2 {
        let journal = restored(base.path());
        let fresh = journal.reserve(request(&op(MAX_CONSUMED_IDS + 7)));
        assert!(matches!(fresh, Admission::Exhausted));
        let old = journal.reserve(request(&op(3)));
        assert!(matches!(old, Admission::Expired));
    }
}

/// More consumed IDs than the bound is never truncated: switching is refused.
#[test]
fn a_journal_over_the_bound_fails_closed_instead_of_truncating() {
    let base = tempfile::tempdir().unwrap();
    seed_tombstones(base.path(), MAX_CONSUMED_IDS + 1);
    let journal = restored(base.path());
    let fresh = journal.reserve(request(&op(MAX_CONSUMED_IDS + 7)));
    assert!(matches!(fresh, Admission::Unavailable(_)));
}

/// A second holder of the same state directory cannot switch (503 at the
/// handler) while the first daemon's lock is held.
#[test]
fn a_second_journal_holder_is_refused() {
    let base = tempfile::tempdir().unwrap();
    let first = restored(base.path());
    let second = restored(base.path());
    assert!(matches!(
        second.reserve(request(&op(1))),
        Admission::Unavailable(_)
    ));
    assert!(matches!(first.reserve(request(&op(1))), Admission::New));
}
