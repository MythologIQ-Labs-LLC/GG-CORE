//! Startup reconciliation of the durable cold-switch journal (WS2).
//!
//! Called once by the daemon from `runtime_init::preload_models`, before any
//! preload and before the process sandbox (the compaction needs `mkdir`,
//! `rename` and `fsync`, which the Linux seccomp allowlist denies).
//!
//! Conservative replay: **nothing is ever re-executed.** An operation that
//! was persisted as `running` becomes terminal `unknown` with
//! [`INTERRUPTED`]; the operator verifies the loaded models. By owner
//! direction a restart never restores the source model and never replays
//! an interrupted mutation.

use std::collections::HashMap;
use std::path::Path;

use super::handler::IpcHandler;
use super::protocol_switch_types::{ModelSwitchPhase, ModelSwitchStatusRequest};
use super::switch_journal::{
    unix_now, SwitchJournal, COMPLETED_TTL, MAX_CONSUMED_IDS, MAX_DETAIL_CHARS, MAX_RECORDS,
};
use super::switch_journal_store::{self as store, JournalFile, PersistedRecord};

/// Terminal detail of an operation a restart interrupted.
pub(super) const INTERRUPTED: &str =
    "interrupted by daemon restart; not re-executed; verify loaded models";

/// What reconciliation decided: live records (newest first), consumed IDs
/// whose outcome is gone, and how many running operations became unknown.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Reconciled {
    pub(super) live: Vec<PersistedRecord>,
    pub(super) tombstones: Vec<String>,
    pub(super) interrupted: usize,
}

impl IpcHandler {
    /// Restore the durable switch journal from `<base_path>/state`. Never
    /// aborts startup: if the state cannot be restored, new model switches
    /// are refused for this run (with code 503) and a security warning is
    /// logged, because a consumed operation ID could otherwise be reused
    /// after the next restart.
    pub fn restore_switch_journal(&self, base_path: &Path) {
        restore_into(&self.switch_journal, base_path);
    }
}

impl crate::Runtime {
    /// [`IpcHandler::restore_switch_journal`] for this runtime's base path.
    /// The daemon calls it once, before preload and the process sandbox.
    pub fn restore_switch_journal(&self) {
        self.ipc_handler
            .restore_switch_journal(&self.config.base_path);
    }
}

/// [`IpcHandler::restore_switch_journal`] on the journal itself.
pub(super) fn restore_into(journal: &SwitchJournal, base_path: &Path) {
    match restore(base_path) {
        Ok((reconciled, salvaged, file)) => {
            let Reconciled {
                live,
                tombstones,
                interrupted,
            } = reconciled;
            eprintln!(
                "Switch journal: {} operation(s), {} consumed ID(s), \
                 {interrupted} interrupted -> unknown, {salvaged} damaged record(s) kept consumed",
                live.len(),
                tombstones.len(),
            );
            journal.install(live, tombstones, file);
        }
        Err(e) => {
            tracing::warn!(
                target: "gg_core::security",
                "switch journal unavailable: {e}; model switching is refused"
            );
            eprintln!("Switch journal UNAVAILABLE ({e}): model switching is refused");
            let reason = format!("switch journal is not durable ({e}); switching refused");
            journal.mark_unavailable(reason);
        }
    }
}

/// Lock, read, reconcile, compact (temp + fsync + rename + dir fsync) and
/// open for append. The lock is taken before anything is read or written.
fn restore(base: &Path) -> std::io::Result<(Reconciled, usize, JournalFile)> {
    let dir = store::ensure_dir(base)?;
    let lock = store::acquire_lock(&dir)?;
    let loaded = store::read_journal(&dir)?;
    let salvaged = loaded.salvaged.len();
    let mut records = loaded.records;
    records.extend(loaded.salvaged.into_iter().map(PersistedRecord::tombstone));
    let reconciled = reconcile(fold(records), unix_now())?;
    let mut compacted = reconciled.live.clone();
    let tombstones = reconciled.tombstones.iter().cloned();
    compacted.extend(tombstones.map(PersistedRecord::tombstone));
    store::compact(&dir, &compacted)?;
    let file = JournalFile::open(&dir, lock)?;
    Ok((reconciled, salvaged, file))
}

/// The latest integrity-checked record per operation ID. A tombstone is
/// final; a record that is not self-consistent keeps its ID consumed.
pub(super) fn fold(records: Vec<PersistedRecord>) -> Vec<PersistedRecord> {
    let mut latest: HashMap<String, PersistedRecord> = HashMap::new();
    for record in records {
        let valid_id = ModelSwitchStatusRequest::new(record.operation_id.clone())
            .validate()
            .is_ok();
        if !valid_id
            || latest
                .get(&record.operation_id)
                .is_some_and(|r| r.is_tombstone())
        {
            continue;
        }
        let record = sanitize(record);
        latest.insert(record.operation_id.clone(), record);
    }
    latest.into_values().collect()
}

/// Bound the detail, never claim readiness, and turn a record whose parts
/// disagree with its ID into a tombstone.
fn sanitize(mut record: PersistedRecord) -> PersistedRecord {
    let id = record.operation_id.clone();
    let consistent = match (&record.request, &record.status) {
        (Some(req), Some(status)) => {
            req.validate().is_ok()
                && req.operation_id == id
                && status.operation_id == id
                && (status.from_id.as_str(), status.to_id.as_str())
                    == (req.from_id.as_str(), req.to_id.as_str())
        }
        _ => false,
    };
    let Some(status) = record.status.as_mut().filter(|_| consistent) else {
        return PersistedRecord::tombstone(id);
    };
    status.ready = false;
    if let Some(detail) = status.detail.as_mut() {
        *detail = detail.chars().take(MAX_DETAIL_CHARS).collect();
    }
    record
}

/// Running becomes `unknown` (never re-executed); expired becomes a
/// tombstone; the existing record and tombstone bounds are kept.
pub(super) fn reconcile(records: Vec<PersistedRecord>, now: u64) -> std::io::Result<Reconciled> {
    let mut out = Reconciled::default();
    for mut record in records {
        let has_request = record.request.is_some();
        let Some(status) = record.status.as_mut().filter(|_| has_request) else {
            out.tombstones.push(record.operation_id);
            continue;
        };
        if status.phase == ModelSwitchPhase::Running {
            status.phase = ModelSwitchPhase::Unknown;
            status.detail = Some(INTERRUPTED.to_string());
            (status.to_handle, status.to_backend, status.to_capabilities) = (None, None, None);
            record.finished_unix_s = Some(now);
            out.interrupted += 1;
        }
        let finished = *record.finished_unix_s.get_or_insert(now);
        if now.saturating_sub(finished) >= COMPLETED_TTL.as_secs() {
            out.tombstones.push(record.operation_id);
        } else {
            out.live.push(record);
        }
    }
    bound(&mut out)?;
    Ok(out)
}

/// Keep at most `MAX_RECORDS` live outcomes (the oldest excess become
/// tombstones, IDs still consumed). No ID is ever dropped: more than
/// `MAX_CONSUMED_IDS` consumed IDs fails closed instead of truncating.
fn bound(out: &mut Reconciled) -> std::io::Result<()> {
    out.live
        .sort_by_key(|r| std::cmp::Reverse(r.finished_unix_s));
    if out.live.len() > MAX_RECORDS {
        let excess = out.live.split_off(MAX_RECORDS);
        out.tombstones
            .extend(excess.into_iter().map(|r| r.operation_id));
    }
    if out.live.len() + out.tombstones.len() > MAX_CONSUMED_IDS {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "switch journal holds more consumed operation IDs than its bound",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "switch_reconcile_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "switch_reconcile_handler_tests.rs"]
mod handler_tests;

#[cfg(test)]
#[path = "switch_reconcile_bound_tests.rs"]
mod bound_tests;
