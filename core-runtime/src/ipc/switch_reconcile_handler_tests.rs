//! WS2: the IPC handler's switch answers after a daemon restart (the
//! restored journal behind `start_model_switch` / `read_model_switch`).

use std::path::Path;

use super::*;
use crate::ipc::protocol::{IpcMessage, ModelSwitchRequest, ModelSwitchStatusRequest};
use crate::ipc::switch_journal::Admission;
use crate::models::transition::SwitchOutcome;

const OP: &str = "5555555555555555555555555555555555555555555555555555555555555555";

fn request(to: &str) -> ModelSwitchRequest {
    ModelSwitchRequest::new(
        OP.into(),
        "a".into(),
        1,
        format!("models/{to}"),
        to.into(),
        30_000,
    )
}

/// A daemon runtime on `base` whose journal was restored as at startup.
fn runtime(base: &Path) -> crate::Runtime {
    let config = crate::RuntimeConfig {
        base_path: base.to_path_buf(),
        ..Default::default()
    };
    let runtime = crate::Runtime::new(config);
    runtime.restore_switch_journal();
    runtime
}

/// A reused ID is refused with 409 after a restart; the persisted status is
/// served instead of 404; an identical retry only reads it back.
#[tokio::test]
async fn reused_operation_id_after_restart_is_refused_with_409() {
    let base = tempfile::tempdir().unwrap();
    let req = request("b.gguf");
    {
        let first = runtime(base.path());
        let journal = &first.ipc_handler.switch_journal;
        assert!(matches!(journal.reserve(req.clone()), Admission::New));
        let outcome = SwitchOutcome::Unknown {
            reason: "seeded".into(),
        };
        journal.complete(&req.operation_id, outcome);
    } // daemon stops
    let second = runtime(base.path());
    let handler = &second.ipc_handler;
    let refused = handler.start_model_switch(request("substituted.gguf"));
    assert!(
        matches!(refused, IpcMessage::Error { code: 409, .. }),
        "{refused:?}"
    );
    let lookup = handler.read_model_switch(ModelSwitchStatusRequest::new(OP.into()));
    let IpcMessage::ModelSwitchStatusResponse(status) = lookup else {
        panic!("persisted status expected, got {lookup:?}")
    };
    assert_eq!(status.phase, ModelSwitchPhase::Unknown);
    let repeat = handler.start_model_switch(req);
    assert!(matches!(repeat, IpcMessage::ModelSwitchResponse(s) if s == status));
}

/// Without a durable journal the daemon refuses to start a switch (503)
/// rather than admit an ID a later restart could forget.
#[tokio::test]
async fn unrestorable_journal_refuses_switches_with_503() {
    let base = tempfile::tempdir().unwrap();
    std::fs::write(base.path().join(store::STATE_DIR), b"not a directory").unwrap();
    let daemon = runtime(base.path());
    let refused = daemon.ipc_handler.start_model_switch(request("b.gguf"));
    assert!(
        matches!(refused, IpcMessage::Error { code: 503, .. }),
        "{refused:?}"
    );
}
