// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Python Session classes for inference operations (text-based v1 API)

use std::sync::Arc;

use pyo3::prelude::*;
use tokio::runtime::Runtime as TokioRuntime;

use super::exceptions::AuthenticationError;
use super::inference::{InferenceParams, InferenceResult};
use crate::engine::InferenceParams as RustParams;
use crate::ipc::SessionToken;
use crate::Runtime as CoreRuntime;

/// Synchronous session for inference operations
///
/// Use as a context manager:
/// ```python
/// with runtime.session() as session:
///     result = session.infer("model-id", "Hello world")
/// ```
#[pyclass]
pub struct Session {
    runtime: Arc<CoreRuntime>,
    tokio: Arc<TokioRuntime>,
    token: SessionToken,
    valid: bool,
}

impl Session {
    pub(super) fn new(
        runtime: Arc<CoreRuntime>,
        tokio: Arc<TokioRuntime>,
        token: SessionToken,
    ) -> Self {
        Self {
            runtime,
            tokio,
            token,
            valid: true,
        }
    }

    fn check_valid(&self) -> PyResult<()> {
        if !self.valid {
            return Err(AuthenticationError::new_err("session has been closed"));
        }
        self.tokio
            .block_on(async { self.runtime.ipc_handler.auth.validate(&self.token).await })
            .map_err(|e| AuthenticationError::new_err(e.to_string()))
    }
}

#[pymethods]
impl Session {
    /// Run inference on a model (text-based)
    ///
    /// Args:
    ///     model_id: Model identifier string
    ///     prompt: Text prompt for generation
    ///     params: Optional inference parameters
    ///
    /// Returns:
    ///     InferenceResult with generated text
    #[pyo3(signature = (model_id, prompt, params=None))]
    fn infer(
        &self,
        model_id: &str,
        prompt: &str,
        params: Option<&InferenceParams>,
    ) -> PyResult<InferenceResult> {
        self.check_valid()?;

        let rust_params = params.map(RustParams::from).unwrap_or_default();

        // Route through the security-enforcing façade (scan -> engine ->
        // sanitize). No worker runs in the Python binding, so the old
        // enqueue+await path deadlocked. SecurityRejected surfaces as the
        // gg_core.InferenceError exception via `From<InferenceError> for PyErr`.
        let result = self.tokio.block_on(async {
            self.runtime
                .infer(model_id, prompt, &rust_params)
                .await
                .map_err(PyErr::from)
        })?;

        Ok(InferenceResult::from(result))
    }

    /// Load a model via lifecycle coordinator
    ///
    /// Args:
    ///     model_path: Path to model file (relative to base_path)
    ///
    /// Returns:
    ///     Handle ID of the loaded model
    fn load_model(&self, model_path: &str) -> PyResult<u64> {
        self.check_valid()?;

        // Admitted embedded load (plan v4 §6): weights plus `max_concurrent`
        // prepared contexts are reserved before any context exists.
        let lifecycle = &self.runtime.model_lifecycle;
        let limits = lifecycle.resource_limits();
        let spec = crate::models::PoolSpec::embedded(limits);
        let loader = &self.runtime.model_loader;
        let to_py = |e: crate::models::ModelOpError| match e {
            crate::models::ModelOpError::Path(e) => pyo3::PyErr::from(e),
            // Backend failures keep their pre-pool Python exception type.
            crate::models::ModelOpError::Backend(m) => {
                pyo3::PyErr::from(crate::engine::InferenceError::ModelError(m))
            }
            other => pyo3::exceptions::PyRuntimeError::new_err(other.to_string()),
        };
        let prepared =
            crate::models::prepare_model_with_spec(loader, limits, model_path, None, spec)
                .map_err(to_py)?;
        let loaded = self
            .tokio
            .block_on(crate::models::register_prepared(lifecycle, prepared))
            .map_err(to_py)?;
        Ok(loaded.handle_id)
    }

    /// Unload a model via lifecycle coordinator
    fn unload_model(&self, model_id: &str) -> PyResult<()> {
        self.check_valid()?;

        self.tokio
            .block_on(async { self.runtime.model_lifecycle.unload(model_id).await })
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

        Ok(())
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __exit__(
        &mut self,
        _exc_type: Option<Py<PyAny>>,
        _exc_val: Option<Py<PyAny>>,
        _exc_tb: Option<Py<PyAny>>,
    ) -> bool {
        self.valid = false;
        false
    }
}

/// Async session for asyncio-based inference
///
/// Use with async context manager:
/// ```python
/// async with runtime.session_async() as session:
///     result = await session.infer("model-id", "Hello")
/// ```
#[pyclass]
pub struct AsyncSession {
    runtime: Arc<CoreRuntime>,
    token: SessionToken,
    valid: bool,
}

impl AsyncSession {
    pub(super) fn new(runtime: Arc<CoreRuntime>, token: SessionToken) -> Self {
        Self {
            runtime,
            token,
            valid: true,
        }
    }
}

#[pymethods]
impl AsyncSession {
    /// Async inference (text-based)
    #[pyo3(signature = (model_id, prompt, params=None))]
    fn infer<'py>(
        &self,
        py: Python<'py>,
        model_id: String,
        prompt: String,
        params: Option<InferenceParams>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if !self.valid {
            return Err(AuthenticationError::new_err("session closed"));
        }

        let runtime = self.runtime.clone();
        let token = self.token.clone();
        let rust_params = params.as_ref().map(RustParams::from).unwrap_or_default();

        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            runtime
                .ipc_handler
                .auth
                .validate(&token)
                .await
                .map_err(|e| AuthenticationError::new_err(e.to_string()))?;

            // Route through the security-enforcing façade (see Session::infer).
            let result = runtime
                .infer(&model_id, &prompt, &rust_params)
                .await
                .map_err(PyErr::from)?;

            Ok(InferenceResult::from(result))
        })
    }

    fn __aenter__<'py>(slf: PyRef<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        if !slf.valid {
            return Err(AuthenticationError::new_err("session closed"));
        }
        let future = context_future(py)?;
        future.call_method1("set_result", (slf,))?;
        Ok(future)
    }

    fn __aexit__<'py>(
        &mut self,
        py: Python<'py>,
        _exc_type: Option<Py<PyAny>>,
        _exc_val: Option<Py<PyAny>>,
        _exc_tb: Option<Py<PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.valid = false;
        let future = context_future(py)?;
        // Never suppress body exceptions, including asyncio cancellation.
        future.call_method1("set_result", (false,))?;
        Ok(future)
    }
}

// Context entry/exit do no I/O. A resolved asyncio Future provides the
// required awaitable on the caller's running loop without spawning a task.
fn context_future<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
    py.import("asyncio")?
        .call_method0("get_running_loop")?
        .call_method0("create_future")
}
}
