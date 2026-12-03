//! `adaptive_status_request` handler (sidecar `impl IpcHandler`; Section 4
//! Razor: `handler.rs` is over cap). Authenticated and read-only: it copies
//! the adaptive status cell and never loads, unloads, switches, reserves
//! memory or enqueues work. The dispatch arm lives in `handler.rs`
//! (see `integrator.patch`).

use std::time::Instant;

use super::handler::{HandlerError, IpcHandler};
use super::protocol_adaptive_types::AdaptiveStatusResponse;
use crate::ipc::auth::SessionToken;
use crate::models::adaptive_runtime::status::{daemon_status, AdaptiveStatusCell};

/// The response body for `cell` at `now`.
pub(super) fn adaptive_status_response(
    cell: &AdaptiveStatusCell,
    now: Instant,
) -> AdaptiveStatusResponse {
    cell.snapshot(now).into()
}

impl IpcHandler {
    /// The daemon's adaptive status, after authentication (refused with
    /// `NotAuthenticated`/`Auth` exactly like every authenticated frame).
    // Called only by the `handler.rs` dispatch arm (`integrator.patch`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) async fn adaptive_status(
        &self,
        session: Option<&SessionToken>,
    ) -> Result<AdaptiveStatusResponse, HandlerError> {
        self.require_auth(session).await?;
        Ok(adaptive_status_response(daemon_status(), Instant::now()))
    }
}

#[cfg(test)]
#[path = "handler_adaptive_tests.rs"]
mod tests;
