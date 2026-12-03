//! Bounded, connection-independent status journal for cold model switches.
//!
//! A client-generated CSPRNG operation ID is the reconnect capability,
//! protected *in addition* by normal session authentication at the handler.
//! The server never lists IDs, accepts client-written status, or retries a
//! second model mutation for the same ID. Expired IDs remain blocked by
//! tombstones and are never silently dropped: at most `MAX_CONSUMED_IDS`
//! IDs (live records plus tombstones) can ever be consumed, and once that
//! bound is reached every new switch is refused with
//! `journal_capacity_exhausted`. Recovery from that state is the explicit
//! offline archive (`models switch-journal-archive --confirm`, daemon
//! stopped; see `switch_journal_archive.rs`); the daemon never purges it.
//!
//! Durability (WS2): the daemon restores the journal from its state file at
//! startup (`switch_reconcile.rs`); from then on an admission is persisted
//! *before* the switch starts, and every outcome after it. After a restart a
//! persisted operation keeps its status, its ID stays consumed, and one that
//! was still running reads `unknown`: it is never re-executed, and the
//! source model is never restored automatically. Embedded and test handlers
//! that were never restored stay process-local, as before.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};
use super::switch_journal_store::{JournalFile, PersistedRecord};
use crate::models::transition::SwitchOutcome;

#[path = "switch_journal_outcome.rs"]
mod outcome;
#[path = "switch_journal_record.rs"]
mod record;
use record::Record;

pub(super) const MAX_RECORDS: usize = 64;
pub(super) const COMPLETED_TTL: Duration = Duration::from_secs(600);
pub(super) const MAX_DETAIL_CHARS: usize = 256;
/// Most operation IDs one journal can ever consume (live plus tombstones).
pub(super) const MAX_CONSUMED_IDS: usize = 1024;

/// Where records go besides memory.
#[derive(Default)]
enum Store {
    /// Never restored (embedded and test handlers): process-local.
    #[default]
    Memory,
    /// Restored at daemon startup: admissions and outcomes are appended.
    Durable(JournalFile),
    /// Restore failed: lookups still work; new switches are refused.
    Unavailable(String),
    /// Test-only: a store whose every append fails.
    #[cfg(test)]
    FailWrites,
}

#[derive(Default)]
pub(super) struct SwitchJournal {
    records: Mutex<HashMap<String, Record>>,
    expired: Mutex<VecDeque<String>>,
    store: Mutex<Store>,
}

pub(super) enum Admission {
    New,
    Repeat(ModelSwitchStatusResponse),
    Conflict,
    /// `MAX_RECORDS` live outcomes are retained; one expires within the TTL.
    Capacity,
    /// `MAX_CONSUMED_IDS` IDs are consumed: refused until an explicit
    /// offline journal archive (`journal_capacity_exhausted`).
    Exhausted,
    /// The ID finished more than the TTL ago; its outcome is gone and the
    /// ID can never start another switch.
    Expired,
    /// The admission could not be made durable; nothing was started.
    Unavailable(String),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Turn records finished more than the TTL ago into tombstones. Active
/// operations are never expired and no consumed ID is ever dropped: the
/// total stays within `MAX_CONSUMED_IDS` because admission enforces it.
fn expire(records: &mut HashMap<String, Record>, expired: &mut VecDeque<String>) {
    records.retain(|id, entry| {
        let live = entry
            .finished_at
            .is_none_or(|time| time.elapsed() < COMPLETED_TTL);
        if !live {
            expired.push_back(id.clone());
        }
        live
    });
}

/// The answer for an ID already consumed, or for any new ID once the
/// bounded history is full; `None` admits a new operation.
fn prior(
    records: &HashMap<String, Record>,
    expired: &VecDeque<String>,
    request: &ModelSwitchRequest,
) -> Option<Admission> {
    if expired.contains(&request.operation_id) {
        return Some(Admission::Expired);
    }
    if let Some(entry) = records.get(&request.operation_id) {
        return Some(if entry.request == *request {
            Admission::Repeat(entry.status.clone())
        } else {
            Admission::Conflict
        });
    }
    // Known reconnects remain read-only at saturation. Unknown IDs
    // cannot start another mutation once replay history is full.
    if records.len() + expired.len() >= MAX_CONSUMED_IDS {
        return Some(Admission::Exhausted);
    }
    (records.len() >= MAX_RECORDS).then_some(Admission::Capacity)
}

impl SwitchJournal {
    pub(super) fn reserve(&self, request: ModelSwitchRequest) -> Admission {
        let mut records = lock(&self.records);
        let mut expired = lock(&self.expired);
        // Make status lookup and replay semantics agree at the TTL boundary.
        expire(&mut records, &mut expired);
        if let Some(answer) = prior(&records, &expired, &request) {
            if matches!(answer, Admission::Exhausted) {
                tracing::error!(
                    target: "gg_core::switch",
                    "journal_capacity_exhausted: all {MAX_CONSUMED_IDS} switch operation IDs \
                     are consumed; new switches are refused until an offline journal archive"
                );
            }
            return answer;
        }
        let record = Record::running(request);
        // Durable before admitted, and so before any model mutation: a
        // restart can never forget this ID, and a failed append starts nothing.
        if let Err(reason) = self.persist(&record) {
            return Admission::Unavailable(reason);
        }
        records.insert(record.request.operation_id.clone(), record);
        Admission::New
    }

    pub(super) fn status(&self, operation_id: &str) -> Option<ModelSwitchStatusResponse> {
        let records = lock(&self.records);
        let entry = records.get(operation_id)?;
        if entry
            .finished_at
            .is_some_and(|time| time.elapsed() >= COMPLETED_TTL)
        {
            return None;
        }
        Some(entry.status.clone())
    }

    pub(super) fn complete(&self, operation_id: &str, outcome: SwitchOutcome) {
        let mut records = lock(&self.records);
        let Some(entry) = records.get_mut(operation_id) else {
            return; // an unregistered operation cannot publish a result
        };
        outcome::apply(&mut entry.status, outcome);
        entry.finished_at = Some(Instant::now());
        entry.finished_unix_s = Some(unix_now());
        if let Err(reason) = self.persist(entry) {
            // The live status is still served; after a restart this
            // operation reads `unknown` (never re-executed).
            tracing::error!(target: "gg_core::switch", "{reason}; outcome not persisted");
        }
    }

    fn persist(&self, record: &Record) -> Result<(), String> {
        match &mut *lock(&self.store) {
            Store::Memory => Ok(()),
            Store::Unavailable(reason) => Err(reason.clone()),
            Store::Durable(file) => file
                .append(&record.persisted())
                .map_err(|e| format!("switch journal write failed: {e}")),
            #[cfg(test)]
            Store::FailWrites => Err("switch journal write failed: injected".into()),
        }
    }

    /// Startup only: install reconciled records and tombstones, then make
    /// every later admission durable through `file`.
    pub(super) fn install(
        &self,
        live: Vec<PersistedRecord>,
        tombstones: Vec<String>,
        file: JournalFile,
    ) {
        let now = unix_now();
        let mut records = lock(&self.records);
        let mut expired = lock(&self.expired);
        for record in live {
            if let Some(restored) = Record::restored(record, now) {
                records.insert(restored.request.operation_id.clone(), restored);
            }
        }
        expired.extend(tombstones);
        *lock(&self.store) = Store::Durable(file);
    }

    /// Startup only: the state file could not be restored. Switching is
    /// refused (an ID could otherwise be reused after the next restart).
    pub(super) fn mark_unavailable(&self, reason: String) {
        *lock(&self.store) = Store::Unavailable(reason);
    }

    /// Test-only: make every later append fail.
    #[cfg(test)]
    pub(super) fn fail_writes(&self) {
        *lock(&self.store) = Store::FailWrites;
    }
}

#[cfg(test)]
#[path = "switch_journal_tests.rs"]
mod tests;
