//! One in-memory journal entry (sidecar of `switch_journal.rs`).

use std::time::{Duration, Instant};

use super::super::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusResponse};
use super::super::switch_journal_store::PersistedRecord;

pub(super) struct Record {
    pub(super) request: ModelSwitchRequest,
    pub(super) status: ModelSwitchStatusResponse,
    pub(super) finished_at: Option<Instant>,
    /// Wall-clock completion, persisted so the TTL survives a restart.
    pub(super) finished_unix_s: Option<u64>,
}

impl Record {
    /// A new, running operation.
    pub(super) fn running(request: ModelSwitchRequest) -> Self {
        let status = ModelSwitchStatusResponse::new(
            request.operation_id.clone(),
            request.from_id.clone(),
            request.to_id.clone(),
        );
        Self {
            request,
            status,
            finished_at: None,
            finished_unix_s: None,
        }
    }

    pub(super) fn persisted(&self) -> PersistedRecord {
        PersistedRecord::live(
            self.request.clone(),
            self.status.clone(),
            self.finished_unix_s,
        )
    }

    /// A reconciled record from the state file; its remaining TTL is kept.
    pub(super) fn restored(record: PersistedRecord, now_unix_s: u64) -> Option<Self> {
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
