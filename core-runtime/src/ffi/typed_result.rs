// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed inference result marshaling and release for the FFI (#171).
//!
//! Every buffer handed to C is allocated by Rust and released only by the
//! matching `core_free_*` function: vectors as one boxed `[f32]` slice of
//! `count * dimensions`, label strings as `CString`s, label arrays as one
//! boxed `[CoreLabelScore]` slice of `label_count`.

use std::ffi::CString;
use std::ptr::slice_from_raw_parts_mut;

use super::error::{set_last_error, CoreErrorCode};
use super::types::{CoreClassificationResult, CoreEmbeddingResult, CoreLabelScore};
use crate::engine::{EmbeddingResult, InferenceOutput};

fn unexpected_output() -> CoreErrorCode {
    set_last_error("model output type does not match the requested task");
    CoreErrorCode::InferenceFailed
}

/// Flatten one or more embeddings row-major into `out`. Every row must have
/// the same dimensions (one model, one embedding size).
pub(super) fn write_embeddings(
    output: InferenceOutput,
    out: &mut CoreEmbeddingResult,
) -> CoreErrorCode {
    let rows: Vec<EmbeddingResult> = match output {
        InferenceOutput::Embedding(e) => vec![e],
        InferenceOutput::EmbeddingBatch(batch) => batch,
        _ => return unexpected_output(),
    };
    let dimensions = rows.first().map_or(0, |row| row.vector.len());
    if dimensions == 0 || rows.iter().any(|row| row.vector.len() != dimensions) {
        set_last_error("embedding rows are empty or have inconsistent dimensions");
        return CoreErrorCode::InferenceFailed;
    }
    let Some(total) = rows.len().checked_mul(dimensions) else {
        set_last_error("embedding result size overflows");
        return CoreErrorCode::InferenceFailed;
    };
    let mut flat = Vec::with_capacity(total);
    for row in &rows {
        flat.extend_from_slice(&row.vector);
    }
    let boxed: Box<[f32]> = flat.into_boxed_slice();
    out.count = rows.len();
    out.dimensions = dimensions;
    out.vectors = Box::into_raw(boxed) as *mut f32;
    CoreErrorCode::Ok
}

fn label_cstring(label: String) -> Result<CString, CoreErrorCode> {
    CString::new(label).map_err(|_| {
        set_last_error("classification label contains a NUL byte");
        CoreErrorCode::InferenceFailed
    })
}

/// Copy a classification into `out`. All strings are converted before any
/// raw pointer is published, so a failure leaks nothing.
pub(super) fn write_classification(
    output: InferenceOutput,
    out: &mut CoreClassificationResult,
) -> CoreErrorCode {
    let InferenceOutput::Classification(c) = output else {
        return unexpected_output();
    };
    let label = match label_cstring(c.label) {
        Ok(label) => label,
        Err(code) => return code,
    };
    let mut labels = Vec::with_capacity(c.all_labels.len());
    for (text, confidence) in c.all_labels {
        match label_cstring(text) {
            Ok(text) => labels.push((text, confidence)),
            Err(code) => return code,
        }
    }
    let scores: Box<[CoreLabelScore]> = labels
        .into_iter()
        .map(|(text, confidence)| CoreLabelScore {
            label: text.into_raw(),
            confidence,
        })
        .collect();
    out.label_count = scores.len();
    out.all_labels = if scores.is_empty() {
        std::ptr::null_mut()
    } else {
        Box::into_raw(scores) as *mut CoreLabelScore
    };
    out.label = label.into_raw();
    out.confidence = c.confidence;
    CoreErrorCode::Ok
}

/// Free an embedding result's vectors and reset it to empty.
/// # Safety
/// `result` must be null or point to a `CoreEmbeddingResult` that is empty
/// (zeroed) or was populated by `core_embed`/`core_embed_batch` and not
/// modified since. Safe to call again on the same (now empty) struct.
#[no_mangle]
pub unsafe extern "C" fn core_free_embedding_result(result: *mut CoreEmbeddingResult) {
    if result.is_null() {
        return;
    }
    let r = &mut *result;
    if !r.vectors.is_null() {
        let len = r.count.saturating_mul(r.dimensions);
        drop(Box::from_raw(slice_from_raw_parts_mut(r.vectors, len)));
    }
    *r = CoreEmbeddingResult::default();
}

/// Free a classification result's strings and label array and reset it to
/// empty.
/// # Safety
/// `result` must be null or point to a `CoreClassificationResult` that is
/// empty (zeroed) or was populated by `core_classify` and not modified since.
/// Safe to call again on the same (now empty) struct.
#[no_mangle]
pub unsafe extern "C" fn core_free_classification_result(result: *mut CoreClassificationResult) {
    if result.is_null() {
        return;
    }
    let r = &mut *result;
    if !r.all_labels.is_null() {
        let scores = Box::from_raw(slice_from_raw_parts_mut(r.all_labels, r.label_count));
        for score in scores.iter() {
            if !score.label.is_null() {
                drop(CString::from_raw(score.label));
            }
        }
    }
    if !r.label.is_null() {
        drop(CString::from_raw(r.label));
    }
    *r = CoreClassificationResult::default();
}

#[cfg(test)]
#[path = "typed_result_tests.rs"]
mod tests;
