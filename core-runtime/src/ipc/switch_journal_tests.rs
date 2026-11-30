//! Unit tests for the switch journal (bounded, read-only retries).

use super::*;
use crate::ipc::protocol_switch_types::ModelSwitchPhase;
use crate::models::transition::SwitchRefusal;

fn request(id: char, target: &str) -> ModelSwitchRequest {
    ModelSwitchRequest::new(
        id.to_string().repeat(64),
        "a".into(),
        1,
        format!("models/{target}.gguf"),
        target.into(),
        30000,
    )
}

#[test]
fn identical_retry_is_read_only_but_conflicting_payload_refuses() {
    let journal = SwitchJournal::default();
    let a = request('a', "b");
    assert!(matches!(journal.reserve(a.clone()), Admission::New));
    assert!(matches!(journal.reserve(a.clone()), Admission::Repeat(_)));
    let changed = request('a', "different");
    assert!(matches!(journal.reserve(changed), Admission::Conflict));
    assert_eq!(
        journal.status(&a.operation_id).unwrap().phase,
        ModelSwitchPhase::Running
    );
}

#[test]
fn finished_status_survives_retry_without_claiming_readiness() {
    let journal = SwitchJournal::default();
    let a = request('b', "c");
    assert!(matches!(journal.reserve(a.clone()), Admission::New));
    journal.complete(
        &a.operation_id,
        SwitchOutcome::Switched {
            from_handle: 1,
            to_handle: 2,
            release_ms: 12,
            load_ms: 25,
            target: Default::default(),
        },
    );
    let Admission::Repeat(status) = journal.reserve(a.clone()) else {
        panic!("same id must never create a second switch");
    };
    assert_eq!(status.phase, ModelSwitchPhase::LoadedUnverified);
    assert_eq!(status.to_handle, Some(2));
    assert!(!status.ready);
    assert_eq!(journal.status(&a.operation_id), Some(status));
}

#[test]
fn records_are_bounded_without_dropping_a_running_operation() {
    let journal = SwitchJournal::default();
    for n in 0..MAX_RECORDS {
        let id = format!("{n:064x}");
        let mut r = request('f', "b");
        r.operation_id = id;
        assert!(matches!(journal.reserve(r), Admission::New));
    }
    assert!(matches!(
        journal.reserve(request('e', "b")),
        Admission::Capacity
    ));
    assert_eq!(
        journal.status(&format!("{:064x}", 0)).unwrap().phase,
        ModelSwitchPhase::Running
    );
}

fn expire(journal: &SwitchJournal, id: &str) {
    let past = Instant::now()
        .checked_sub(COMPLETED_TTL + Duration::from_secs(1))
        .expect("host uptime exceeds the journal TTL");
    lock(&journal.records)
        .get_mut(id)
        .expect("recorded")
        .finished_at = Some(past);
}

#[test]
fn expired_operation_id_is_never_readmitted_as_a_new_switch() {
    let journal = SwitchJournal::default();
    let a = request('c', "d");
    assert!(matches!(journal.reserve(a.clone()), Admission::New));
    journal.complete(
        &a.operation_id,
        SwitchOutcome::Unknown { reason: "x".into() },
    );
    expire(&journal, &a.operation_id);
    assert_eq!(
        journal.status(&a.operation_id),
        None,
        "outcome no longer retained"
    );
    // Same payload or a different one: the expired ID cannot mutate again.
    assert!(matches!(journal.reserve(a.clone()), Admission::Expired));
    assert!(matches!(
        journal.reserve(request('c', "e")),
        Admission::Expired
    ));
    assert!(matches!(journal.reserve(request('d', "d")), Admission::New));
}

/// Every consumed ID stays blocked; at `MAX_CONSUMED_IDS` (live plus
/// tombstones) new IDs are refused with `Exhausted`, never by dropping one.
#[test]
fn consumed_id_bound_refuses_new_mutations_and_keeps_every_old_id() {
    let journal = SwitchJournal::default();
    let running = request('e', "b");
    assert!(matches!(journal.reserve(running.clone()), Admission::New));
    for n in 0..MAX_CONSUMED_IDS - 1 {
        let mut r = request('f', "b");
        r.operation_id = format!("{n:064x}");
        assert!(matches!(journal.reserve(r.clone()), Admission::New), "{n}");
        journal.complete(
            &r.operation_id,
            SwitchOutcome::Unknown { reason: "x".into() },
        );
        expire(&journal, &r.operation_id);
    }
    let mut new_id = request('f', "b");
    new_id.operation_id = format!("{MAX_CONSUMED_IDS:064x}");
    assert!(matches!(journal.reserve(new_id), Admission::Exhausted));
    assert_eq!(journal.expired.lock().unwrap().len(), MAX_CONSUMED_IDS - 1);
    for n in [0, MAX_CONSUMED_IDS / 2, MAX_CONSUMED_IDS - 2] {
        let mut old = request('f', "b");
        old.operation_id = format!("{n:064x}");
        assert!(matches!(journal.reserve(old), Admission::Expired), "{n}");
    }
    assert!(matches!(
        journal.reserve(running.clone()),
        Admission::Repeat(_)
    ));
    assert_eq!(
        journal.status(&running.operation_id).unwrap().phase,
        ModelSwitchPhase::Running
    );
}

#[test]
fn simultaneous_ttl_expiry_never_drops_a_consumed_id() {
    let journal = SwitchJournal::default();
    {
        let mut expired = journal.expired.lock().unwrap();
        for n in 0..MAX_CONSUMED_IDS - 2 {
            expired.push_back(format!("{n:064x}"));
        }
    }
    let mut first = request('a', "b");
    first.operation_id = format!("{:064x}", MAX_CONSUMED_IDS);
    let mut second = request('b', "b");
    second.operation_id = format!("{:064x}", MAX_CONSUMED_IDS + 1);
    for r in [&first, &second] {
        assert!(matches!(journal.reserve(r.clone()), Admission::New));
    }
    for r in [&first, &second] {
        let reason = "expired".into();
        journal.complete(&r.operation_id, SwitchOutcome::Unknown { reason });
        expire(&journal, &r.operation_id);
    }
    let mut unseen = request('c', "b");
    unseen.operation_id = format!("{:064x}", MAX_CONSUMED_IDS + 2);
    assert!(matches!(journal.reserve(unseen), Admission::Exhausted));
    assert!(matches!(journal.reserve(first), Admission::Expired));
    assert!(matches!(journal.reserve(second), Admission::Expired));
    assert_eq!(journal.expired.lock().unwrap().len(), MAX_CONSUMED_IDS);
}

/// A failed durable append admits nothing: the ID is not recorded.
#[test]
fn a_failed_append_admits_nothing() {
    let journal = SwitchJournal::default();
    journal.fail_writes();
    let a = request('a', "b");
    assert!(matches!(
        journal.reserve(a.clone()),
        Admission::Unavailable(_)
    ));
    assert_eq!(journal.status(&a.operation_id), None);
}

#[test]
fn release_pending_status_states_the_outage_and_the_recovery() {
    let journal = SwitchJournal::default();
    let a = request('d', "b");
    assert!(matches!(journal.reserve(a.clone()), Admission::New));
    journal.complete(
        &a.operation_id,
        SwitchOutcome::ReleasePending {
            from_handle: 1,
            pending: 1,
        },
    );
    let status = journal.status(&a.operation_id).expect("recorded");
    assert_eq!(status.phase, ModelSwitchPhase::ReleasePending);
    assert!(!status.ready);
    assert_eq!(status.to_handle, None);
    let detail = status.detail.expect("detail");
    assert!(detail.contains("no model is serving"), "{detail}");
    assert!(detail.contains("explicit model load"), "{detail}");
    assert!(detail.chars().count() <= MAX_DETAIL_CHARS);
}

#[test]
fn drain_timeout_is_a_refusal_that_states_the_source_still_serves() {
    let journal = SwitchJournal::default();
    let a = request('e', "b");
    assert!(matches!(journal.reserve(a.clone()), Admission::New));
    journal.complete(
        &a.operation_id,
        SwitchOutcome::Refused(SwitchRefusal::DrainTimedOut { pending: 2 }),
    );
    let status = journal.status(&a.operation_id).expect("recorded");
    assert_eq!(
        status.phase,
        ModelSwitchPhase::Refused,
        "not the outage phase"
    );
    assert!(!status.ready);
    assert_eq!(status.to_handle, None);
    let detail = status.detail.expect("detail");
    assert!(detail.contains("2 in-flight request(s)"), "{detail}");
    assert!(
        detail.contains("still serving under its original handle"),
        "{detail}"
    );
    assert!(detail.contains("target not loaded"), "{detail}");
    assert!(detail.chars().count() <= MAX_DETAIL_CHARS);
}
