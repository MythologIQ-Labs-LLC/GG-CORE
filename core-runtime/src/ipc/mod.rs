//! IPC module for CORE Runtime.
//!
//! Handles named pipe/Unix socket communication with authenticated callers.
//! This is the ONLY external interface - no HTTP/REST/WebSocket allowed.

mod admission;
mod auth;
mod auth_session;
mod conn_writer;
mod connections;
pub mod encoding;
mod handler;
mod handler_adaptive;
mod handler_capabilities;
mod handler_models;
mod handler_selection;
mod handler_switch;
mod health_handler;
mod listener;
pub mod protocol;
pub mod protocol_adaptive_types;
pub mod protocol_artifact_pin;
pub mod protocol_capability_types;
pub mod protocol_codec;
pub mod protocol_compat;
pub mod protocol_model_types;
pub mod protocol_release_types;
pub mod protocol_selection_types;
pub mod protocol_structured;
pub mod protocol_switch_types;
pub mod protocol_typed;
pub mod protocol_types;
pub mod protocol_usage_types;
pub(crate) mod reuse_scope;
pub mod server;
#[cfg(unix)]
mod stale_socket;
mod stream_bridge;
mod switch_journal;
mod switch_journal_archive;
mod switch_journal_store;
mod switch_reconcile;

pub use auth::{AuthError, SessionAuth, SessionToken};
pub use conn_writer::{ConnWriter, WriteError};
pub use connections::{
    ConnectionConfig, ConnectionGuard, ConnectionPool, IpcServerConfig, OwnedConnectionGuard,
};
pub use encoding::{get_encoder, TokenEncoder, V1Encoder, V2Encoder};
pub use handler::{HandlerError, IpcHandler, IpcHandlerConfig, StreamSender};
pub use protocol::{
    decode_message, decode_message_binary, encode_message, encode_message_binary,
    HealthCheckResponse, HealthCheckType, InferenceRequest, InferenceResponse, IpcMessage,
    ModelInfo, ModelLoadRequest, ModelLoadResponse, ModelUnloadRequest, ModelUnloadResponse,
    ModelsListResponse, ProtocolError, ProtocolVersion, RequestId, StreamChunk, WarmupRequest,
    WarmupResponse,
};
#[cfg(unix)]
pub use stale_socket::reclaim_stale_socket;
pub use stream_bridge::IpcStreamBridge;
pub use switch_journal_archive::{archive_switch_journal, SwitchJournalArchive};
// Re-export MetricsSnapshot for IPC consumers
pub use crate::telemetry::MetricsSnapshot;
