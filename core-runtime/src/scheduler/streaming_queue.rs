//! Streaming request queue types.
//!
//! Streaming requests go through the worker loop just like regular
//! requests, but deliver tokens via an mpsc channel instead of a
//! oneshot response.

use std::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::engine::{InferenceConfig, ReuseScope, TokenStreamSender};

/// Channel type for streaming token delivery.
pub type TokenStreamTx = TokenStreamSender;

/// A queued streaming inference request.
pub struct StreamingQueuedRequest {
    pub id: u64,
    pub model_id: String,
    pub prompt: String,
    pub config: InferenceConfig,
    pub enqueued_at: Instant,
    pub deadline: Option<Instant>,
    pub cancelled: CancellationToken,
    pub token_sender: TokenStreamTx,
    /// Prefix-reuse scope of the authenticated IPC session; `None` never
    /// reuses or keeps KV.
    pub reuse_scope: Option<ReuseScope>,
}

impl StreamingQueuedRequest {
    /// Check if request has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.is_cancelled()
    }

    /// Check if request has exceeded its deadline.
    pub fn is_expired(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() > d)
    }
}
