// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! PyO3 Python bindings for GG-CORE (text-based v1 API)

pub mod exceptions;
pub mod inference;
pub mod models;
pub mod runtime;
pub mod session;
pub mod streaming;
pub mod typed;

use pyo3::prelude::*;

/// GG-CORE native module, imported by the `gg_core` package as
/// `gg_core._core` (maturin `module-name`), so the init symbol must be
/// `PyInit__core`.
#[pymodule]
#[pyo3(name = "_core")]
fn gg_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<runtime::Runtime>()?;
    m.add_class::<session::Session>()?;
    m.add_class::<session::AsyncSession>()?;
    m.add_class::<inference::InferenceParams>()?;
    m.add_class::<inference::InferenceResult>()?;
    m.add_class::<models::ModelInfo>()?;
    m.add_class::<streaming::StreamingResult>()?;
    m.add_class::<streaming::StreamingIterator>()?;
    add_exceptions(m)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}

/// Register the exception hierarchy that `gg_core/__init__.py` re-exports.
fn add_exceptions(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("CoreError", py.get_type::<exceptions::CoreError>())?;
    m.add(
        "AuthenticationError",
        py.get_type::<exceptions::AuthenticationError>(),
    )?;
    m.add(
        "InferenceError",
        py.get_type::<exceptions::InferenceError>(),
    )?;
    m.add("ModelError", py.get_type::<exceptions::ModelError>())?;
    m.add("TimeoutError", py.get_type::<exceptions::TimeoutError>())?;
    m.add(
        "CancellationError",
        py.get_type::<exceptions::CancellationError>(),
    )?;
    Ok(())
}
