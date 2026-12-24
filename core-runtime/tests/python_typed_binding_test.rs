// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed inference seam of the PyO3 bindings (#171), without embedding a
//! Python interpreter: façade outputs map to the shapes `Runtime.embed` and
//! `Runtime.classify` return, and a mismatched output kind is refused rather
//! than coerced. Compile-gated on the `python` feature.

#![cfg(feature = "python")]

use gg_core::engine::{ClassificationResult, EmbeddingResult, InferenceOutput};
use gg_core::python::typed::{
    classification_value, embedding_value, ClassificationValue, EmbeddingValue,
};

fn row(values: &[f32]) -> EmbeddingResult {
    EmbeddingResult {
        vector: values.to_vec(),
        dimensions: values.len(),
    }
}

#[test]
fn single_embedding_maps_to_one_vector() {
    let value = embedding_value(InferenceOutput::Embedding(row(&[0.25, -0.5])));
    assert_eq!(value, Ok(EmbeddingValue::Single(vec![0.25, -0.5])));
}

#[test]
fn batch_embedding_maps_to_rows_in_input_order() {
    let output = InferenceOutput::EmbeddingBatch(vec![row(&[1.0]), row(&[2.0])]);
    let value = embedding_value(output);
    assert_eq!(value, Ok(EmbeddingValue::Batch(vec![vec![1.0], vec![2.0]])));
}

#[test]
fn classification_maps_label_confidence_and_all_labels() {
    let output = InferenceOutput::Classification(ClassificationResult {
        label: "positive".into(),
        confidence: 0.75,
        all_labels: vec![("positive".into(), 0.75), ("negative".into(), 0.25)],
    });
    let expected = ClassificationValue {
        label: "positive".into(),
        confidence: 0.75,
        all_labels: vec![("positive".into(), 0.75), ("negative".into(), 0.25)],
    };
    assert_eq!(classification_value(output), Ok(expected));
}

#[test]
fn mismatched_output_kind_is_refused() {
    let classification = InferenceOutput::Classification(ClassificationResult {
        label: "x".into(),
        confidence: 1.0,
        all_labels: vec![("x".into(), 1.0)],
    });
    assert!(embedding_value(classification).is_err());
    assert!(classification_value(InferenceOutput::Embedding(row(&[1.0]))).is_err());
}
