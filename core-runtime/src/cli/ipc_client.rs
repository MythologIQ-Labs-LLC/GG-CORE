// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! IPC client for CLI commands.
//!
//! Connects to running GG-CORE instance via named pipe/Unix socket
//! to perform health checks and other operations.

use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(unix)]
use tokio::time::timeout;

#[path = "ipc_client_framing.rs"]
mod framing;
#[path = "ipc_client_reply.rs"]
mod reply;

use crate::engine::InferenceParams;
use crate::ipc::protocol::{
    decode_message, encode_message, HealthCheckResponse, HealthCheckType, InferenceRequest,
    IpcMessage, ModelsListResponse, RequestId,
};
use crate::telemetry::MetricsSnapshot;

fn emit_stream_receipt(chunk: &crate::ipc::protocol::StreamChunk) {
    let Ok(tag) = std::env::var("GG_CORE_STREAM_RECEIPT") else {
        return;
    };
    if tag.len() != 32 || !tag.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    // Keep terminal metadata separate from untrusted generated stdout.
    let receipt = serde_json::json!({
        "finish_reason": chunk.finish_reason,
        "prompt_tokens": chunk.prompt_tokens,
        "completion_tokens": chunk.completion_tokens,
    });
    eprintln!("gg-core-stream:{tag}:{receipt}");
}

/// CLI client errors.
#[derive(Error, Debug)]
pub enum CliError {
    #[error("Connection failed: {0}")]
    ConnectionFailed(String),

    #[error("Timeout waiting for response")]
    Timeout,

    #[error("Protocol error: {0}")]
    Protocol(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Health check returned unhealthy")]
    Unhealthy,
}

/// IPC client for CLI health probe commands.
pub struct CliIpcClient {
    pub(super) socket_path: String,
    pub(super) timeout_duration: Duration,
}

impl CliIpcClient {
    /// Create a new CLI IPC client.
    pub fn new(socket_path: String) -> Self {
        Self {
            socket_path,
            timeout_duration: Duration::from_secs(5),
        }
    }

    /// Set custom timeout duration.
    pub fn with_timeout(mut self, duration: Duration) -> Self {
        self.timeout_duration = duration;
        self
    }

    /// Perform a health check via IPC.
    pub async fn check_health(&self, check_type: HealthCheckType) -> Result<bool, CliError> {
        let response = self.send_health_request(check_type).await?;
        Ok(response.ok)
    }

    /// Get full health report via IPC.
    pub async fn get_health_report(&self) -> Result<HealthCheckResponse, CliError> {
        self.send_health_request(HealthCheckType::Full).await
    }

    /// Get metrics snapshot via IPC.
    pub async fn get_metrics(&self) -> Result<MetricsSnapshot, CliError> {
        let message = IpcMessage::MetricsRequest;
        let request_bytes =
            encode_message(&message).map_err(|e| CliError::Protocol(e.to_string()))?;

        let response_bytes = self.send_receive(&request_bytes).await?;

        let response =
            decode_message(&response_bytes).map_err(|e| CliError::Protocol(e.to_string()))?;

        match response {
            IpcMessage::MetricsResponse(snapshot) => Ok(snapshot),
            IpcMessage::Error { message, .. } => Err(CliError::Protocol(message)),
            _ => Err(CliError::Protocol("Unexpected response type".to_string())),
        }
    }

    /// Get the read-only model inventory for unauthenticated health/status probes.
    /// The daemon deliberately redacts task capabilities on this path.
    pub async fn get_models(&self) -> Result<ModelsListResponse, CliError> {
        self.get_models_with_auth(false).await
    }

    /// Get model task capabilities only after the session handshake.
    /// Used by the CLI models-list command, not unauthenticated status probes.
    pub async fn get_models_authenticated(&self) -> Result<ModelsListResponse, CliError> {
        self.get_models_with_auth(true).await
    }

    async fn get_models_with_auth(
        &self,
        authenticate: bool,
    ) -> Result<ModelsListResponse, CliError> {
        let message = IpcMessage::ModelsRequest;
        let request_bytes =
            encode_message(&message).map_err(|e| CliError::Protocol(e.to_string()))?;

        let response_bytes = if authenticate {
            self.send_receive_authenticated(&request_bytes).await?
        } else {
            self.send_receive(&request_bytes).await?
        };

        let response =
            decode_message(&response_bytes).map_err(|e| CliError::Protocol(e.to_string()))?;

        match response {
            IpcMessage::ModelsResponse(models) => Ok(models),
            IpcMessage::Error { message, .. } => Err(CliError::Protocol(message)),
            _ => Err(CliError::Protocol("Unexpected response type".to_string())),
        }
    }

    /// Send inference request and return response text.
    pub async fn send_inference(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
    ) -> Result<String, CliError> {
        let request_id = RequestId(1);
        let request = InferenceRequest {
            request_id,
            model_id: model_id.to_string(),
            prompt: prompt.to_string(),
            parameters: params.clone(),
        };
        let message = IpcMessage::InferenceRequest(request);
        let request_bytes =
            encode_message(&message).map_err(|e| CliError::Protocol(e.to_string()))?;

        // Inference requires a session: handshake on this same connection.
        let response_bytes = self.send_receive_authenticated(&request_bytes).await?;
        reply::decode_inference_reply(&response_bytes, request_id)
    }

    /// Send streaming inference request, printing tokens as they arrive.
    pub async fn send_streaming_inference(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
    ) -> Result<String, CliError> {
        let mut params = params.clone();
        params.stream = true;

        let request_id = RequestId(1);
        let request = InferenceRequest {
            request_id,
            model_id: model_id.to_string(),
            prompt: prompt.to_string(),
            parameters: params,
        };
        let message = IpcMessage::InferenceRequest(request);
        let request_bytes =
            encode_message(&message).map_err(|e| CliError::Protocol(e.to_string()))?;

        self.receive_streaming_response(&request_bytes, request_id)
            .await
    }

    /// Streaming inference also requires a session: connect, handshake on
    /// the same connection, then stream the request.
    async fn receive_streaming_response(
        &self,
        request: &[u8],
        expected_id: RequestId,
    ) -> Result<String, CliError> {
        let mut stream = self.connect_authenticated().await?;
        self.handshake_on(&mut stream).await?;
        self.stream_exchange(&mut stream, request, expected_id)
            .await
    }

    async fn stream_exchange<S>(
        &self,
        stream: &mut S,
        request: &[u8],
        expected_id: RequestId,
    ) -> Result<String, CliError>
    where
        S: AsyncReadExt + AsyncWriteExt + Unpin,
    {
        // The daemon's request deadline + client grace is a total stream
        // budget. Per-frame timeouts alone can be evaded by endless chunks.
        let deadline = tokio::time::Instant::now() + self.timeout_duration;
        self.write_request_frame(stream, request).await?;

        let mut full_output = String::new();

        // Preserve the per-frame stall guard, also refusing endless valid
        // chunks once the absolute stream budget has expired.
        loop {
            // timeout_at polls a ready response first, so check the clock
            // explicitly as well: a busy peer must not bypass the deadline.
            if tokio::time::Instant::now() >= deadline {
                return Err(CliError::Timeout);
            }
            let response = tokio::time::timeout_at(deadline, self.read_response_frame(stream))
                .await
                .map_err(|_| CliError::Timeout)??;

            let message =
                decode_message(&response).map_err(|e| CliError::Protocol(e.to_string()))?;

            match message {
                IpcMessage::StreamChunk(chunk) => {
                    if chunk.request_id != expected_id {
                        return Err(CliError::Protocol("Stream request ID mismatch".into()));
                    }
                    // The daemon reports stream failures (unknown model,
                    // validation, engine errors) as a chunk carrying `error`.
                    if chunk.is_final || chunk.error.is_some() {
                        emit_stream_receipt(&chunk);
                    }
                    if let Some(err) = chunk.error {
                        return Err(CliError::Protocol(err));
                    }
                    if let Some(text) = &chunk.text {
                        print!("{}", text);
                        // stdout is line-buffered even when piped; flush so
                        // a consumer (file, orchestrator) sees tokens live.
                        let _ = std::io::Write::flush(&mut std::io::stdout());
                        full_output.push_str(text);
                    }
                    if chunk.is_final {
                        println!();
                        break;
                    }
                }
                IpcMessage::Error { message, .. } => {
                    return Err(CliError::Protocol(message));
                }
                _ => {
                    return Err(CliError::Protocol("Unexpected response type".to_string()));
                }
            }
        }

        Ok(full_output)
    }

    async fn send_health_request(
        &self,
        check_type: HealthCheckType,
    ) -> Result<HealthCheckResponse, CliError> {
        let message = IpcMessage::HealthCheck { check_type };
        let request_bytes =
            encode_message(&message).map_err(|e| CliError::Protocol(e.to_string()))?;

        let response_bytes = self.send_receive(&request_bytes).await?;

        let response =
            decode_message(&response_bytes).map_err(|e| CliError::Protocol(e.to_string()))?;

        match response {
            IpcMessage::HealthResponse(health_response) => Ok(health_response),
            IpcMessage::Error { message, .. } => Err(CliError::Protocol(message)),
            _ => Err(CliError::Protocol("Unexpected response type".to_string())),
        }
    }

    #[cfg(unix)]
    async fn send_receive(&self, request: &[u8]) -> Result<Vec<u8>, CliError> {
        use tokio::net::UnixStream;

        let connect_future = UnixStream::connect(&self.socket_path);
        let mut stream = timeout(self.timeout_duration, connect_future)
            .await
            .map_err(|_| CliError::Timeout)?
            .map_err(|e| CliError::ConnectionFailed(e.to_string()))?;

        self.exchange_data(&mut stream, request).await
    }

    /// Open a Windows pipe with a single bounded retry window. Retry only
    /// ERROR_PIPE_BUSY (231), never access denied, missing pipe or failed
    /// authentication. The same helper is used by both authenticated and
    /// read-only CLI paths so bursts behave consistently.
    #[cfg(windows)]
    pub(super) async fn open_windows_pipe(
        &self,
    ) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, CliError> {
        use tokio::net::windows::named_pipe::ClientOptions;

        const ERROR_PIPE_BUSY: i32 = 231;
        const RETRY_INTERVAL: Duration = Duration::from_millis(20);
        let deadline = tokio::time::Instant::now() + self.timeout_duration;
        loop {
            match ClientOptions::new().open(&self.socket_path) {
                Ok(pipe) => return Ok(pipe),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return Err(CliError::Timeout);
                    }
                    tokio::time::sleep_until(std::cmp::min(now + RETRY_INTERVAL, deadline)).await;
                }
                Err(e) => return Err(CliError::ConnectionFailed(e.to_string())),
            }
        }
    }

    #[cfg(windows)]
    async fn send_receive(&self, request: &[u8]) -> Result<Vec<u8>, CliError> {
        let mut pipe = self.open_windows_pipe().await?;
        self.exchange_data(&mut pipe, request).await
    }

    pub(super) async fn exchange_data<S>(
        &self,
        stream: &mut S,
        request: &[u8],
    ) -> Result<Vec<u8>, CliError>
    where
        S: AsyncReadExt + AsyncWriteExt + Unpin,
    {
        self.write_request_frame(stream, request).await?;
        self.read_response_frame(stream).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_ipc_client_creation() {
        let client = CliIpcClient::new("/test/socket".to_string());
        assert_eq!(client.socket_path, "/test/socket");
        assert_eq!(client.timeout_duration, Duration::from_secs(5));
    }

    #[test]
    fn test_cli_ipc_client_with_timeout() {
        let client =
            CliIpcClient::new("/test/socket".to_string()).with_timeout(Duration::from_secs(10));
        assert_eq!(client.timeout_duration, Duration::from_secs(10));
    }

    #[test]
    fn test_cli_ipc_client_custom_timeout_chaining() {
        let client = CliIpcClient::new("/socket".to_string())
            .with_timeout(Duration::from_millis(500))
            .with_timeout(Duration::from_secs(30)); // Override
        assert_eq!(client.timeout_duration, Duration::from_secs(30));
    }

    #[test]
    fn test_cli_error_display() {
        let err = CliError::ConnectionFailed("refused".to_string());
        assert!(err.to_string().contains("refused"));

        let err = CliError::Timeout;
        assert!(err.to_string().contains("Timeout"));

        let err = CliError::Protocol("invalid".to_string());
        assert!(err.to_string().contains("invalid"));

        let err = CliError::Unhealthy;
        assert!(err.to_string().contains("unhealthy"));
    }

    #[test]
    fn test_cli_error_from_io() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "not found");
        let cli_err: CliError = io_err.into();
        assert!(matches!(cli_err, CliError::Io(_)));
    }

    #[tokio::test]
    async fn test_check_health_connection_failure() {
        let client = CliIpcClient::new("/nonexistent/socket".to_string());
        let result = client.check_health(HealthCheckType::Full).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_check_health_liveness_connection_failure() {
        let client = CliIpcClient::new("/nonexistent/socket".to_string());
        let result = client.check_health(HealthCheckType::Liveness).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_check_health_readiness_connection_failure() {
        let client = CliIpcClient::new("/nonexistent/socket".to_string());
        let result = client.check_health(HealthCheckType::Readiness).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_get_health_report_connection_failure() {
        let client = CliIpcClient::new("/nonexistent/socket".to_string());
        let result = client.get_health_report().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_client_with_short_timeout() {
        let client = CliIpcClient::new("/nonexistent/socket".to_string())
            .with_timeout(Duration::from_millis(1));
        let result = client.check_health(HealthCheckType::Full).await;
        // Should fail quickly due to short timeout or connection refused
        assert!(result.is_err());
    }

    #[test]
    fn test_cli_error_variants() {
        // Ensure all error variants are constructible
        let errors: Vec<CliError> = vec![
            CliError::ConnectionFailed("test".into()),
            CliError::Timeout,
            CliError::Protocol("test".into()),
            CliError::Io(std::io::Error::other("test")),
            CliError::Unhealthy,
        ];

        for err in errors {
            // All errors should have a displayable message
            assert!(!err.to_string().is_empty());
        }
    }
}

#[cfg(all(test, unix))]
#[path = "ipc_client_models_auth_tests.rs"]
mod models_auth_tests;
