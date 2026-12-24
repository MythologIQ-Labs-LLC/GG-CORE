//! `adaptive_status_request` handler (sidecar `impl IpcHandler`; Section 4
//! Razor: `handler.rs` is over cap). Authenticated and read-only: it copies
//! the adaptive status cell and never loads, unloads, switches, reserves
//! memory or enqueues work. Dispatched from `handler.rs`.

use std::time::Instant;

use super::handler::{HandlerError, IpcHandler};
use super::protocol_adaptive_types::AdaptiveStatusResponse;
use crate::ipc::auth::SessionToken;
use crate::models::adaptive_runtime::status::{daemon_status, AdaptiveStatusCell};

/// The response body for `cell` at `now`: the snapshot (with the last
/// switch trigger and memory readings, #137) and the last attempt's cause
/// from one lock acquisition (#137 R3).
pub(super) fn adaptive_status_response(
    cell: &AdaptiveStatusCell,
    now: Instant,
) -> AdaptiveStatusResponse {
    let (snapshot, cause) = cell.snapshot_with_cause(now);
    let mut response = AdaptiveStatusResponse::from(snapshot);
    response.last_switch_cause = cause.map(Into::into);
    response
}

impl IpcHandler {
    /// The daemon's adaptive status, after authentication (refused with
    /// `NotAuthenticated`/`Auth` exactly like every authenticated frame).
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

#[cfg(test)]
#[path = "handler_adaptive_cause_tests.rs"]
mod cause_tests;

#[cfg(test)]
#[path = "handler_adaptive_memory_tests.rs"]
mod memory_tests;
