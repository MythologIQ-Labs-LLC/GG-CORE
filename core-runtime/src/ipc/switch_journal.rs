//! Bounded, connection-independent status journal for cold model switches.
//!
//! A client-generated CSPRNG operation ID is the reconnect capability,
//! protected *in addition* by normal session authentication at the handler.
//! The server never lists IDs, accepts client-written status, or retries a
//! second model mutation for the same ID. Expired IDs remain blocked by
//! tombstones. When the bounded history fills, new switches are refused
//! instead of evicting replay evidence.
//!
//! Durability (WS2): the daemon restores the journal from its state file at
//! startup (`switch_reconcile.rs`); from then on an admission is persisted
//! *before* the switch starts, and every outcome after it. After a restart a
//! persisted operation keeps its status, its ID stays consumed, and one that
//! was still running reads `unknown`: it is never re-executed. Embedded and
//! test handlers that were never restored stay process-local, as before.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};
use super::switch_journal_store::{JournalFile, PersistedRecord};
use crate::models::transition::SwitchOutcome;

#[path = "switch_journal_outcome.rs"]
mod outcome;

pub(super) const MAX_RECORDS: usize = 64;
pub(super) const COMPLETED_TTL: Duration = Duration::from_secs(600);
pub(super) const MAX_DETAIL_CHARS: usize = 256;
pub(super) const MAX_EXPIRED_IDS: usize = 1024;

struct Record {
    request: ModelSwitchRequest,
    status: ModelSwitchStatusResponse,
    finished_at: Option<Instant>,
    /// Wall-clock completion, persisted so the TTL survives a restart.
    finished_unix_s: Option<u64>,
}

impl Record {
    fn persisted(&self) -> PersistedRecord {
        PersistedRecord::live(
            self.request.clone(),
            self.status.clone(),
            self.finished_unix_s,
        )
    }

    /// A reconciled record from the state file; its remaining TTL is kept.
    fn restored(record: PersistedRecord, now_unix_s: u64) -> Option<Self> {
        let finished_at = record.finished_unix_s.map(|at| {
            let age = Duration::from_secs(now_unix_s.saturating_sub(at));
            // An uptime shorter than the age keeps the record live longer
            // (conservative: the ID is consumed either way).
            Instant::now().checked_sub(age).unwrap_or_else(Instant::now)
        });
        Some(Self {
            request: record.request?,
            status: record.status?,
            finished_at,
            finished_unix_s: record.finished_unix_s,
        })
    }
}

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
    Capacity,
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
/// operations are never expired; consumed IDs are never evicted (once the
/// tombstone list is full, unseen IDs are refused at admission instead).
fn expire(records: &mut HashMap<String, Record>, expired: &mut VecDeque<String>) {
    records.retain(|id, entry| {
        let live = entry
            .finished_at
            .is_none_or(|time| time.elapsed() < COMPLETED_TTL);
        if !live && expired.len() < MAX_EXPIRED_IDS {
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
    (expired.len() >= MAX_EXPIRED_IDS || records.len() >= MAX_RECORDS)
        .then_some(Admission::Capacity)
}

impl SwitchJournal {
    pub(super) fn reserve(&self, request: ModelSwitchRequest) -> Admission {
        let mut records = lock(&self.records);
        let mut expired = lock(&self.expired);
        // Make status lookup and replay semantics agree at the TTL boundary.
        expire(&mut records, &mut expired);
        if let Some(answer) = prior(&records, &expired, &request) {
            return answer;
        }
        let status = ModelSwitchStatusResponse::new(
            request.operation_id.clone(),
            request.from_id.clone(),
            request.to_id.clone(),
        );
        let record = Record {
            request,
            status,
            finished_at: None,
            finished_unix_s: None,
        };
        // Durable before admitted: a restart can never forget this ID.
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
}

#[cfg(test)]
#[path = "switch_journal_tests.rs"]
mod tests;
