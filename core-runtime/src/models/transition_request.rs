//! The cold-switch request (sidecar of `transition.rs`, Section 4 Razor).

use super::{Duration, ModelHandle, ReleasePolicy};

/// One operator request to switch the serving model from A to B.
#[derive(Debug, Clone)]
pub(crate) struct ColdSwitchRequest {
    pub(crate) from_id: String,
    /// The exact instance the operator observed; a replacement is refused.
    pub(crate) expected_handle: ModelHandle,
    pub(crate) to_path: String,
    pub(crate) to_id: String,
    /// Bound on waiting for A's in-flight requests to release its memory.
    pub(crate) release_wait: Duration,
    /// How A is closed while requests hold it. Not on the wire: the IPC path
    /// always uses the production policy, drain before unload (S9 decision).
    pub(crate) policy: ReleasePolicy,
    /// When set, B's bytes must hash to this digest before any backend reads
    /// them (an operator-pinned tier); otherwise B is refused and A restored.
    pub(crate) expected_to_sha256: Option<String>,
}

impl ColdSwitchRequest {
    /// The operator (IPC/CLI) request. The release policy is always the
    /// production policy, [`ReleasePolicy::DrainBeforeUnload`] (S9 owner
    /// decision 2026-12-02); it is not selectable by a client.
    pub(crate) fn operator(
        from_id: String,
        expected_handle: ModelHandle,
        to_path: String,
        to_id: String,
        release_wait: Duration,
    ) -> Self {
        Self {
            from_id,
            expected_handle,
            to_path,
            to_id,
            release_wait,
            policy: ReleasePolicy::DrainBeforeUnload,
            expected_to_sha256: None,
        }
    }

    /// Require B to be exactly the pinned bytes (adaptive tiers).
    pub(crate) fn expecting_target_sha256(mut self, sha256: String) -> Self {
        self.expected_to_sha256 = Some(sha256);
        self
    }
}
