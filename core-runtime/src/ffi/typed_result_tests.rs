//! Typed FFI result ownership, split from `typed_result.rs` (Razor).
use super::*;
use crate::engine::ClassificationResult;
use std::ffi::CStr;

fn row(values: &[f32]) -> EmbeddingResult {
    EmbeddingResult {
        vector: values.to_vec(),
        dimensions: values.len(),
    }
}

#[test]
fn single_embedding_is_written_and_freed() {
    let mut out = CoreEmbeddingResult::default();
    let code = write_embeddings(InferenceOutput::Embedding(row(&[0.5, -1.0, 2.0])), &mut out);
    assert_eq!(code, CoreErrorCode::Ok);
    assert_eq!((out.count, out.dimensions), (1, 3));
    // SAFETY: populated by write_embeddings with count * dimensions values.
    let values = unsafe { std::slice::from_raw_parts(out.vectors, 3) };
    assert_eq!(values, &[0.5, -1.0, 2.0]);
    // SAFETY: populated above; the second call sees the reset (empty) struct.
    unsafe {
        core_free_embedding_result(&mut out);
        assert!(out.vectors.is_null());
        assert_eq!((out.count, out.dimensions), (0, 0));
        core_free_embedding_result(&mut out);
    }
}

#[test]
fn batch_embeddings_are_row_major_in_input_order() {
    let mut out = CoreEmbeddingResult::default();
    let batch = InferenceOutput::EmbeddingBatch(vec![row(&[1.0, 2.0]), row(&[3.0, 4.0])]);
    assert_eq!(write_embeddings(batch, &mut out), CoreErrorCode::Ok);
    assert_eq!((out.count, out.dimensions), (2, 2));
    // SAFETY: populated with 2 * 2 values.
    let values = unsafe { std::slice::from_raw_parts(out.vectors, 4) };
    assert_eq!(values, &[1.0, 2.0, 3.0, 4.0]);
    // SAFETY: populated above.
    unsafe { core_free_embedding_result(&mut out) };
}

#[test]
fn ragged_or_wrong_kind_output_is_refused_without_publishing() {
    let mut out = CoreEmbeddingResult::default();
    let ragged = InferenceOutput::EmbeddingBatch(vec![row(&[1.0, 2.0]), row(&[3.0])]);
    assert_eq!(
        write_embeddings(ragged, &mut out),
        CoreErrorCode::InferenceFailed
    );
    assert!(out.vectors.is_null());
    let mut cls = CoreClassificationResult::default();
    let wrong = InferenceOutput::Embedding(row(&[1.0]));
    assert_eq!(
        write_classification(wrong, &mut cls),
        CoreErrorCode::InferenceFailed
    );
    assert!(cls.label.is_null() && cls.all_labels.is_null());
}

#[test]
fn classification_is_written_and_freed() {
    let output = InferenceOutput::Classification(ClassificationResult {
        label: "positive".into(),
        confidence: 0.9,
        all_labels: vec![("positive".into(), 0.9), ("negative".into(), 0.1)],
    });
    let mut out = CoreClassificationResult::default();
    assert_eq!(write_classification(output, &mut out), CoreErrorCode::Ok);
    // SAFETY: populated by write_classification with label_count entries.
    unsafe {
        assert_eq!(CStr::from_ptr(out.label).to_str(), Ok("positive"));
        assert_eq!(out.confidence, 0.9);
        assert_eq!(out.label_count, 2);
        let scores = std::slice::from_raw_parts(out.all_labels, out.label_count);
        assert_eq!(CStr::from_ptr(scores[1].label).to_str(), Ok("negative"));
        assert_eq!(scores[1].confidence, 0.1);
        core_free_classification_result(&mut out);
        assert!(out.label.is_null() && out.all_labels.is_null());
        assert_eq!(out.label_count, 0);
        core_free_classification_result(&mut out);
    }
}

#[test]
fn label_with_nul_byte_is_refused_without_leaking() {
    let output = InferenceOutput::Classification(ClassificationResult {
        label: "ok".into(),
        confidence: 1.0,
        all_labels: vec![("ok".into(), 1.0), ("bad\0label".into(), 0.0)],
    });
    let mut out = CoreClassificationResult::default();
    assert_eq!(
        write_classification(output, &mut out),
        CoreErrorCode::InferenceFailed
    );
    assert!(out.label.is_null() && out.all_labels.is_null());
}

#[test]
fn free_functions_accept_null() {
    // SAFETY: null is explicitly supported.
    unsafe {
        core_free_embedding_result(std::ptr::null_mut());
        core_free_classification_result(std::ptr::null_mut());
    }
}
