// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed inference conversions for the Python bindings (#171).
//!
//! Inputs are bounded before they are copied out of Python (batch length and
//! per-text length checked first); outputs are converted from the façade's
//! validated `InferenceOutput` into a Rust-native shape (testable without an
//! interpreter) and then into Python lists and dicts.

use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};

use super::exceptions::InferenceError;
use crate::engine::{InferenceInput, InferenceOutput, MAX_BATCH_SIZE, MAX_TEXT_BYTES};

/// Embedding output: one vector for a `str`, one per input for a list.
#[derive(Debug, Clone, PartialEq)]
pub enum EmbeddingValue {
    Single(Vec<f32>),
    Batch(Vec<Vec<f32>>),
}

/// Classification output; `all_labels` sorted by confidence descending.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassificationValue {
    pub label: String,
    pub confidence: f32,
    pub all_labels: Vec<(String, f32)>,
}

/// Map a façade embedding output; any other kind is refused, not coerced.
pub fn embedding_value(output: InferenceOutput) -> Result<EmbeddingValue, String> {
    match output {
        InferenceOutput::Embedding(e) => Ok(EmbeddingValue::Single(e.vector)),
        InferenceOutput::EmbeddingBatch(batch) => Ok(EmbeddingValue::Batch(
            batch.into_iter().map(|e| e.vector).collect(),
        )),
        _ => Err("model output type does not match the embedding task".into()),
    }
}

/// Map a façade classification output; any other kind is refused.
pub fn classification_value(output: InferenceOutput) -> Result<ClassificationValue, String> {
    match output {
        InferenceOutput::Classification(c) => Ok(ClassificationValue {
            label: c.label,
            confidence: c.confidence,
            all_labels: c.all_labels,
        }),
        _ => Err("model output type does not match the classification task".into()),
    }
}

fn oversize() -> PyErr {
    InferenceError::new_err(format!(
        "text exceeds maximum size of {MAX_TEXT_BYTES} bytes"
    ))
}

fn check_text(text: &str) -> PyResult<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(oversize());
    }
    if text.is_empty() {
        return Err(InferenceError::new_err("text cannot be empty"));
    }
    Ok(())
}

/// Bound a borrowed text before copying it into an owned single input.
pub fn text_input(text: &str) -> PyResult<InferenceInput> {
    check_text(text)?;
    Ok(InferenceInput::Text(text.to_owned()))
}

/// One `str`, bounded: the code-point count (never more than the UTF-8 byte
/// count) is checked before the text is copied, the byte count after.
fn read_text(obj: &Bound<'_, PyAny>) -> PyResult<String> {
    if !obj.is_instance_of::<PyString>() {
        return Err(PyTypeError::new_err("text must be a str or a list of str"));
    }
    if obj.len()? > MAX_TEXT_BYTES {
        return Err(oversize());
    }
    let text: String = obj.extract()?;
    check_text(&text)?;
    Ok(text)
}

/// Decode a `str` (single input) or a list/tuple of `str` (batch). The batch
/// length is bounded to `1..=MAX_BATCH_SIZE` before any element is read.
pub fn input_from_py(obj: &Bound<'_, PyAny>) -> PyResult<InferenceInput> {
    if obj.is_instance_of::<PyString>() {
        return read_text(obj).map(InferenceInput::Text);
    }
    if !(obj.is_instance_of::<PyList>() || obj.is_instance_of::<PyTuple>()) {
        return Err(PyTypeError::new_err("text must be a str or a list of str"));
    }
    let count = obj.len()?;
    if count == 0 || count > MAX_BATCH_SIZE {
        return Err(InferenceError::new_err(format!(
            "batch size must be in 1..={MAX_BATCH_SIZE}, got {count}"
        )));
    }
    let mut texts = Vec::with_capacity(count);
    for item in obj.try_iter()? {
        if texts.len() == count {
            return Err(InferenceError::new_err("batch changed size while read"));
        }
        texts.push(read_text(&item?)?);
    }
    Ok(InferenceInput::TextBatch(texts))
}

/// `list[float]` for one text, `list[list[float]]` for a batch.
pub fn embedding_to_py(py: Python<'_>, value: EmbeddingValue) -> PyResult<Py<PyAny>> {
    let list = match value {
        EmbeddingValue::Single(vector) => PyList::new(py, vector)?,
        EmbeddingValue::Batch(rows) => PyList::new(py, rows)?,
    };
    Ok(list.into_any().unbind())
}

/// `{"label": str, "confidence": float, "all_labels": [(str, float), ...]}`.
pub fn classification_to_py(
    py: Python<'_>,
    value: ClassificationValue,
) -> PyResult<Bound<'_, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("label", value.label)?;
    dict.set_item("confidence", value.confidence)?;
    dict.set_item("all_labels", PyList::new(py, value.all_labels)?)?;
    Ok(dict)
}
