//! Authenticated cold-switch control path (#137 / #153).
//!
//! All mutations go through the existing canonical lifecycle and the
//! coordinator's operator authority. A switch is detached from its caller,
//! but the bounded, authenticated journal makes retries read-only.
//! A successful registration is explicitly "loaded_unverified", NOT ready.
//! The release policy is always drain before unload (S9 owner decision
//! 2026-12-02); it is not selectable from IPC, the CLI, config or the
//! environment.

use std::sync::Arc;
use std::time::Duration;

use super::handler::IpcHandler;
use super::protocol_switch_types::{ModelSwitchRequest, ModelSwitchStatusRequest};
use super::switch_journal::Admission;
use crate::ipc::protocol::IpcMessage;
use crate::models::registry::ModelHandle;
use crate::models::transition::{
    join_switch, spawn_cold_switch, CanonicalPreparer, ColdSwitchRequest, Preparer, SwitchOutcome,
};

/// The coordinator request for a wire request. Always
/// `ReleasePolicy::DrainBeforeUnload` (via `ColdSwitchRequest::operator`).
pub(super) fn cold_switch_request(request: &ModelSwitchRequest) -> ColdSwitchRequest {
    ColdSwitchRequest::operator(
        request.from_id.clone(),
        ModelHandle::new(request.expected_handle),
        request.to_path.clone(),
        request.to_id.clone(),
        Duration::from_millis(request.release_wait_ms),
    )
}

/// Refusal once every operation ID the journal can hold is consumed. The
/// daemon never purges IDs; recovery is the explicit offline archive
/// (`switch_journal_archive.rs`), with the daemon stopped.
pub(super) const JOURNAL_CAPACITY_EXHAUSTED: &str = "journal_capacity_exhausted: every operation \
    ID this switch journal can hold is consumed; new switches are refused until an operator \
    stops the daemon and runs 'models switch-journal-archive --confirm' (history is archived, \
    not deleted)";

/// The reply for an operation that must not start: a read-only repeat or a
/// refusal. `None` only for a new, durably admitted operation.
fn not_admitted(admission: Admission) -> Option<IpcMessage> {
    let (code, message) = match admission {
        Admission::New => return None,
        Admission::Repeat(existing) => return Some(IpcMessage::ModelSwitchResponse(existing)),
        Admission::Conflict => (
            409,
            "operation_id was already used for a different transition".into(),
        ),
        Admission::Capacity => (
            429,
            "switch operation journal is at capacity; retry after a finished operation expires"
                .into(),
        ),
        Admission::Exhausted => (429, JOURNAL_CAPACITY_EXHAUSTED.into()),
        Admission::Expired => (409, "operation_id has expired and cannot be reused".into()),
        Admission::Unavailable(reason) => (503, reason),
    };
    Some(IpcMessage::Error { code, message })
}

impl IpcHandler {
    pub(super) fn start_model_switch(&self, request: ModelSwitchRequest) -> IpcMessage {
        if let Err(message) = request.validate() {
            return IpcMessage::Error {
                code: 400,
                message: message.into(),
            };
        }
        let operation_id = request.operation_id.clone();
        if let Some(answer) = not_admitted(self.switch_journal.reserve(request.clone())) {
            return answer;
        }
        let (prep, switch) = (
            self.switch_preparer(&request),
            cold_switch_request(&request),
        );
        match spawn_cold_switch(Arc::clone(&self.model_lifecycle), prep, switch) {
            Ok(task) => {
                let journal = Arc::clone(&self.switch_journal);
                let task_operation_id = operation_id.clone();
                tokio::spawn(async move {
                    let outcome = join_switch(task).await;
                    journal.complete(&task_operation_id, outcome);
                });
            }
            Err(refusal) => {
                self.switch_journal
                    .complete(&operation_id, SwitchOutcome::Refused(refusal));
            }
        }
        // The task may have finished already; return the freshest state.
        match self.switch_journal.status(&operation_id) {
            Some(status) => IpcMessage::ModelSwitchResponse(status),
            None => IpcMessage::Error {
                code: 500,
                message: "switch status was not retained".into(),
            },
        }
    }

    /// The canonical preparer, binding the request's artifact-set pin (if
    /// any, already accepted by `validate`) to the load of `to_path` only.
    fn switch_preparer(&self, request: &ModelSwitchRequest) -> Arc<dyn Preparer> {
        let pin = request.artifact_pin().ok().flatten();
        let loader = Arc::clone(&self.model_loader);
        let canonical = self.canonical_preparer();
        crate::models::model_ops::pinned_preparer(canonical, loader, &request.to_path, pin)
    }

    /// The canonical admitted loader, one prepared context per worker loop.
    fn canonical_preparer(&self) -> Arc<dyn Preparer> {
        let limits = self.model_lifecycle.resource_limits();
        Arc::new(CanonicalPreparer {
            loader: Arc::clone(&self.model_loader),
            workers: crate::memory::ResourceLimits::worker_loops(limits),
        })
    }

    pub(super) fn read_model_switch(&self, request: ModelSwitchStatusRequest) -> IpcMessage {
        if let Err(message) = request.validate() {
            return IpcMessage::Error {
                code: 400,
                message: message.into(),
            };
        }
        // Authentication precedes this function. We never enumerate IDs. A
        // restored daemon answers from its durable journal (an interrupted
        // operation reads `unknown`); a missing operation is never
        // re-executed as a form of status recovery.
        match self.switch_journal.status(&request.operation_id) {
            Some(status) => IpcMessage::ModelSwitchStatusResponse(status),
            None => IpcMessage::Error {
                code: 404,
                message: "operation not found in this daemon's switch journal".into(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::transition::ReleasePolicy;

    /// S9 (#137, owner decision 2026-12-02): the IPC switch path always
    /// drains before unloading; the wire format has no policy field at all.
    #[test]
    fn ipc_switch_path_always_drains_before_unload() {
        for wait_ms in [1, 1_000, 120_000] {
            let wire = ModelSwitchRequest::new(
                "a".repeat(64),
                "a".into(),
                3,
                "models/b.gguf".into(),
                "b".into(),
                wait_ms,
            );
            let req = cold_switch_request(&wire);
            assert_eq!(req.policy, ReleasePolicy::DrainBeforeUnload);
            assert_eq!(req.release_wait, Duration::from_millis(wait_ms));
            assert_eq!(req.expected_handle, ModelHandle::new(3));
        }
        let json = serde_json::to_value(ModelSwitchRequest::new(
            "a".repeat(64),
            "a".into(),
            3,
            "models/b.gguf".into(),
            "b".into(),
            1_000,
        ))
        .unwrap();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(!keys
            .iter()
            .any(|k| k.contains("policy") || k.contains("drain")));
    }
}
