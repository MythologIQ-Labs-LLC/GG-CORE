//! External-consumer success path of the typed inference FFI (#171) on the
//! committed tiny ONNX fixtures (synthetic weights: proves the serving path,
//! not model quality), loaded through the canonical
//! `core_model_load` path with a generated digest-bearing manifest.
//!
//! A missing embedder fixture prints `NOT RUN: <reason>`;
//! `GG_CORE_REQUIRE_ONNX_FIXTURE=1` makes that a failure.
//! The classifier fixture is always required and digest checked.

#![cfg(all(feature = "ffi", feature = "onnx"))]

use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

use gg_core::ffi::{
    core_authenticate, core_classify, core_embed, core_embed_batch,
    core_free_classification_result, core_free_embedding_result, core_free_model_metadata,
    core_model_info, core_model_load, core_runtime_create, core_runtime_destroy,
    core_session_release, CoreClassificationResult, CoreConfig, CoreEmbeddingResult, CoreErrorCode,
    CoreModelMetadata, CoreRuntime, CoreSession,
};

#[path = "common/tiny_classifier.rs"]
mod tiny_classifier;

const CLASSIFIER_REL: &str = "models/tiny-classifier/model.onnx";
const REL: &str = "models/tiny-embedder/model.onnx";
const DIM: usize = 8;

/// Stage the committed fixture plus its manifest under a private base.
fn stage() -> Option<(tempfile::TempDir, PathBuf)> {
    let src =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/models/onnx/tiny-embedder");
    if !src.join("model.onnx").is_file() || !src.join("tokenizer.json").is_file() {
        let required = std::env::var("GG_CORE_REQUIRE_ONNX_FIXTURE").as_deref() == Ok("1");
        assert!(!required, "ONNX fixture required but missing at {src:?}");
        eprintln!("NOT RUN: ffi_typed_onnx_test: ONNX fixture missing at {src:?}");
        return None;
    }
    let dir = tempfile::tempdir().expect("private base");
    let base = std::fs::canonicalize(dir.path()).expect("canonical base");
    let model = base.join(REL);
    std::fs::create_dir_all(model.parent().unwrap()).expect("model dir");
    std::fs::copy(src.join("model.onnx"), &model).expect("copy graph");
    std::fs::copy(
        src.join("tokenizer.json"),
        model.with_file_name("tokenizer.json"),
    )
    .expect("copy tokenizer");
    let sha = gg_core::models::integrity::file_sha256_hex(&model).expect("digest");
    let size = std::fs::metadata(&model).expect("size").len();
    let manifest = format!(
        r#"{{"model_id":"tiny-embedder","name":"tiny-embedder","version":"1.0.0",
        "capabilities":["embedding"],"sha256":"{sha}","size_bytes":{size},
        "architecture":"onnx","license":"MIT"}}"#
    );
    std::fs::write(model.with_file_name("model.onnx.manifest.json"), manifest).expect("manifest");
    Some((dir, base))
}

/// Runtime + session on `base`, with the selected model loaded; returns its id.
unsafe fn open(base: &Path, relative_model: &str) -> (*mut CoreRuntime, *mut CoreSession, CString) {
    let token = CString::new("typed-onnx-token").unwrap();
    let base_c = CString::new(base.to_str().expect("UTF-8 base")).unwrap();
    let config = CoreConfig {
        base_path: base_c.as_ptr(),
        auth_token: token.as_ptr(),
        ..Default::default()
    };
    let (mut rt, mut session) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(core_runtime_create(&config, &mut rt), CoreErrorCode::Ok);
    assert_eq!(
        core_authenticate(rt, token.as_ptr(), &mut session),
        CoreErrorCode::Ok
    );
    let (rel, mut handle) = (CString::new(relative_model).unwrap(), 0u64);
    assert_eq!(
        core_model_load(rt, rel.as_ptr(), &mut handle),
        CoreErrorCode::Ok
    );
    let mut meta = CoreModelMetadata::default();
    assert_eq!(core_model_info(rt, handle, &mut meta), CoreErrorCode::Ok);
    let model_id = CStr::from_ptr(meta.name).to_owned();
    core_free_model_metadata(&mut meta);
    (rt, session, model_id)
}

unsafe fn rows(out: &CoreEmbeddingResult) -> &[f32] {
    std::slice::from_raw_parts(out.vectors, out.count * out.dimensions)
}

#[test]
fn embed_batch_and_capability_refusal_through_the_c_abi() {
    let Some((_dir, base)) = stage() else { return };
    // SAFETY: handles and strings below are live for every call that uses them.
    unsafe {
        let (rt, session, model) = open(&base, REL);
        let text = CString::new("the greatest good").unwrap();
        let mut one = CoreEmbeddingResult::default();
        let code = core_embed(rt, session, model.as_ptr(), text.as_ptr(), 30_000, &mut one);
        assert_eq!(code, CoreErrorCode::Ok);
        assert_eq!((one.count, one.dimensions), (1, DIM));
        assert!(rows(&one).iter().all(|v| v.is_finite()));

        let items = ["alpha", "beta", "gamma"].map(|s| CString::new(s).unwrap());
        let ptrs: Vec<*const c_char> = items.iter().map(|s| s.as_ptr()).collect();
        let mut batch = CoreEmbeddingResult::default();
        let code = core_embed_batch(rt, session, model.as_ptr(), ptrs.as_ptr(), 3, 0, &mut batch);
        assert_eq!(code, CoreErrorCode::Ok);
        assert_eq!((batch.count, batch.dimensions), (3, DIM));
        assert!(rows(&batch).iter().all(|v| v.is_finite()));

        // An embedder does not serve classification: explicit refusal.
        let mut cls = CoreClassificationResult::default();
        let code = core_classify(rt, session, model.as_ptr(), text.as_ptr(), 0, &mut cls);
        assert_eq!(code, CoreErrorCode::InvalidParams);
        assert!(cls.label.is_null());

        core_free_embedding_result(&mut one);
        core_free_embedding_result(&mut batch);
        core_free_classification_result(&mut cls);
        assert!(one.vectors.is_null() && batch.vectors.is_null());
        core_session_release(session);
        core_runtime_destroy(rt);
    }
}

/// Stage the independently digest-pinned tiny classifier and ordered labels.
fn stage_classifier() -> (tempfile::TempDir, PathBuf) {
    let src = tiny_classifier::fixture_dir();
    let dir = tempfile::tempdir().expect("private base");
    let base = std::fs::canonicalize(dir.path()).expect("canonical base");
    let model = base.join(CLASSIFIER_REL);
    std::fs::create_dir_all(model.parent().unwrap()).expect("model dir");
    std::fs::copy(src.join("model.onnx"), &model).expect("copy graph");
    std::fs::copy(
        src.join("tokenizer.json"),
        model.with_file_name("tokenizer.json"),
    )
    .expect("copy tokenizer");
    let size = std::fs::metadata(&model).expect("size").len();
    let manifest = serde_json::json!({
        "model_id":tiny_classifier::ID,
        "name":tiny_classifier::ID,
        "version":"1.0.0",
        "capabilities":["text_classification"],
        "labels":tiny_classifier::LABELS,
        "sha256":tiny_classifier::MODEL_SHA256,
        "size_bytes":size,
        "architecture":"onnx",
        "license":"Apache-2.0"
    });
    std::fs::write(
        model.with_file_name("model.onnx.manifest.json"),
        serde_json::to_vec(&manifest).expect("encode manifest"),
    )
    .expect("manifest");
    (dir, base)
}

#[test]
fn classify_real_synthetic_onnx_and_refuse_wrong_task_through_the_c_abi() {
    let (_dir, base) = stage_classifier();
    // SAFETY: all handles and strings are live. C-owned result arrays are read
    // only after success and count checks, and freed by the producing API.
    unsafe {
        let (rt, session, model) = open(&base, CLASSIFIER_REL);
        for (text, winner, runner_up, expected) in tiny_classifier::CASES {
            let text = CString::new(text).unwrap();
            let mut result = CoreClassificationResult::default();
            let code = core_classify(
                rt,
                session,
                model.as_ptr(),
                text.as_ptr(),
                30_000,
                &mut result,
            );
            assert_eq!(code, CoreErrorCode::Ok);
            assert!(!result.label.is_null());
            assert_eq!(CStr::from_ptr(result.label).to_str().unwrap(), winner);
            assert!((result.confidence - expected).abs() < 0.000_01);
            assert_eq!(result.label_count, 2);
            assert!(!result.all_labels.is_null());
            let scores = std::slice::from_raw_parts(result.all_labels, result.label_count);
            assert!(scores.iter().all(|score| !score.label.is_null()));
            assert_eq!(CStr::from_ptr(scores[0].label).to_str().unwrap(), winner);
            assert_eq!(CStr::from_ptr(scores[1].label).to_str().unwrap(), runner_up);
            assert!((scores[0].confidence - expected).abs() < 0.000_01);
            assert!((scores[1].confidence - (1.0 - expected)).abs() < 0.000_01);
            core_free_classification_result(&mut result);
            assert!(result.label.is_null() && result.all_labels.is_null());
            assert_eq!(result.label_count, 0);
        }

        let text = CString::new("hello world").unwrap();
        let mut result = CoreEmbeddingResult::default();
        let code = core_embed(rt, session, model.as_ptr(), text.as_ptr(), 0, &mut result);
        assert_eq!(code, CoreErrorCode::InvalidParams);
        assert!(result.vectors.is_null());
        core_free_embedding_result(&mut result);
        core_session_release(session);
        core_runtime_destroy(rt);
    }
}
