// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Python Runtime class wrapping the Rust runtime

use std::sync::{Arc, Mutex};

use pyo3::prelude::*;
use pyo3::types::PyDict;
use tokio::runtime::Runtime as TokioRuntime;

use super::exceptions::{core_error, AuthenticationError, InferenceError};
use super::session::{AsyncSession, Session};
use super::typed;
use crate::engine::{InferenceCapability, InferenceInput, InferenceOutput};
use crate::ipc::{AuthError, SessionToken};
use crate::Runtime as CoreRuntime;

/// Main runtime entry point for GG-CORE
///
/// Creates and manages the inference runtime with authentication.
///
/// Example:
/// ```python
/// runtime = Runtime(auth_token="your-secret-token", base_path="/models")
/// ```
#[pyclass]
pub struct Runtime {
    inner: Arc<CoreRuntime>,
    tokio: Arc<TokioRuntime>,
    auth_token: String,
    /// Session reused by `embed`/`classify` (authenticated on first use).
    typed_session: Mutex<Option<SessionToken>>,
}

#[pymethods]
impl Runtime {
    /// Create a new runtime instance
    ///
    /// Args:
    ///     auth_token: Authentication token for session validation
    ///     base_path: Optional path to models directory
    ///     max_context_length: Maximum context window (default: 4096)
    ///     max_queue_depth: Maximum request queue depth (default: 1000)
    #[new]
    #[pyo3(signature = (auth_token, base_path=None, max_context_length=4096, max_queue_depth=1000))]
    fn new(
        auth_token: &str,
        base_path: Option<&str>,
        max_context_length: u32,
        max_queue_depth: u32,
    ) -> PyResult<Self> {
        // Create Tokio runtime
        let tokio = TokioRuntime::new().map_err(|e| core_error(format!("tokio init: {}", e)))?;

        // Build config starting from defaults
        let mut config = crate::RuntimeConfig {
            auth_token: auth_token.to_string(),
            max_context_length: max_context_length as usize,
            request_queue: crate::RequestQueueConfig {
                max_pending: max_queue_depth as usize,
                ..Default::default()
            },
            ..Default::default()
        };

        if let Some(path) = base_path {
            config.base_path = std::path::PathBuf::from(path);
        }

        // Initialize runtime (sync - no async new)
        let inner = CoreRuntime::new(config);

        Ok(Self {
            inner: Arc::new(inner),
            tokio: Arc::new(tokio),
            auth_token: auth_token.to_string(),
            typed_session: Mutex::new(None),
        })
    }

    /// Create a synchronous session
    ///
    /// Returns a session context manager for inference operations.
    ///
    /// Example:
    /// ```python
    /// with runtime.session() as session:
    ///     result = session.infer("model", tokens)
    /// ```
    fn session(&self) -> PyResult<Session> {
        let token = self.authenticate()?;
        Ok(Session::new(self.inner.clone(), self.tokio.clone(), token))
    }

    /// Create an async session
    ///
    /// Returns an async session immediately for use with asyncio.
    ///
    /// Example:
    /// ```python
    /// async with runtime.session_async() as session:
    ///     result = await session.infer("model", "Hello")
    /// ```
    fn session_async(&self) -> PyResult<AsyncSession> {
        let token = self.authenticate()?;
        Ok(AsyncSession::new(self.inner.clone(), token))
    }

    /// Get number of loaded models
    fn model_count(&self) -> PyResult<usize> {
        Ok(self
            .tokio
            .block_on(async { self.inner.model_registry.count().await }))
    }

    /// Check if runtime is healthy
    fn is_healthy(&self) -> bool {
        self.tokio.block_on(async {
            let state = self.inner.shutdown.state().await;
            matches!(state, crate::shutdown::ShutdownState::Running)
        })
    }

    /// Embed text through the secure typed inference path.
    ///
    /// Args:
    ///     model_id: Loaded embedding model identifier
    ///     text: A str (returns list[float]) or a list/tuple of 1..=32 str
    ///         (returns list[list[float]], one row per input, in order).
    ///         Each text must be non-empty and at most 65536 UTF-8 bytes.
    ///     timeout_ms: Optional deadline in milliseconds (must be > 0)
    ///
    /// Raises:
    ///     InferenceError: validation, security rejection, unknown model,
    ///         unsupported task, timeout or execution failure
    ///     TypeError: text is not a str or a list/tuple of str
    #[pyo3(signature = (model_id, text, timeout_ms=None))]
    fn embed(
        &self,
        py: Python<'_>,
        model_id: &str,
        text: &Bound<'_, PyAny>,
        timeout_ms: Option<u64>,
    ) -> PyResult<Py<PyAny>> {
        let input = typed::input_from_py(text)?;
        let output = self.run_typed(model_id, input, InferenceCapability::Embedding, timeout_ms)?;
        let value = typed::embedding_value(output).map_err(InferenceError::new_err)?;
        typed::embedding_to_py(py, value)
    }

    /// Classify one text through the secure typed inference path.
    ///
    /// Returns:
    ///     dict with "label" (str), "confidence" (float in [0, 1]) and
    ///     "all_labels" (list of (label, confidence) tuples, highest first)
    #[pyo3(signature = (model_id, text, timeout_ms=None))]
    fn classify<'py>(
        &self,
        py: Python<'py>,
        model_id: &str,
        text: &str,
        timeout_ms: Option<u64>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let input = typed::text_input(text)?;
        let capability = InferenceCapability::TextClassification;
        let output = self.run_typed(model_id, input, capability, timeout_ms)?;
        let value = typed::classification_value(output).map_err(InferenceError::new_err)?;
        typed::classification_to_py(py, value)
    }

    /// Get runtime version
    #[staticmethod]
    fn version() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
}

impl Runtime {
    /// Internal: authenticate and get session token
    fn authenticate(&self) -> PyResult<SessionToken> {
        self.tokio
            .block_on(async {
                self.inner
                    .ipc_handler
                    .auth
                    .authenticate(&self.auth_token)
                    .await
            })
            .map_err(|e| AuthenticationError::new_err(e.to_string()))
    }

    /// Session for typed calls: authenticated once and reused while valid;
    /// re-authenticated only when expired or missing. Rate-limit and other
    /// auth failures propagate (a fresh session never bypasses them).
    fn typed_token(&self) -> PyResult<SessionToken> {
        let mut slot = self
            .typed_session
            .lock()
            .map_err(|_| core_error("typed session lock poisoned"))?;
        if let Some(token) = slot.as_ref() {
            match self
                .tokio
                .block_on(self.inner.ipc_handler.auth.validate(token))
            {
                Ok(()) => return Ok(token.clone()),
                Err(AuthError::SessionExpired | AuthError::SessionNotFound) => {}
                Err(e) => return Err(AuthenticationError::new_err(e.to_string())),
            }
        }
        let token = self.authenticate()?;
        *slot = Some(token.clone());
        Ok(token)
    }

    /// Validated session, then the secure typed façade (validation, ingress
    /// scan, admission, engine, egress). The model is never called directly.
    fn run_typed(
        &self,
        model_id: &str,
        input: InferenceInput,
        capability: InferenceCapability,
        timeout_ms: Option<u64>,
    ) -> PyResult<InferenceOutput> {
        self.typed_token()?;
        self.tokio
            .block_on(
                self.inner
                    .infer_typed(model_id, input, capability, timeout_ms),
            )
            .map_err(PyErr::from)
    }

    /// Get reference to inner runtime (for session use)
    #[allow(dead_code)]
    pub(super) fn inner(&self) -> &Arc<CoreRuntime> {
        &self.inner
    }

    /// Get reference to tokio runtime (for session use)
    #[allow(dead_code)]
    pub(super) fn tokio(&self) -> &Arc<TokioRuntime> {
        &self.tokio
    }
}
