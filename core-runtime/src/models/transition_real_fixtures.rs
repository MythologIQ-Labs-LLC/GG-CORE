//! Real-model fixtures for the cross-backend switch tests (WS2): a private,
//! canonical base path holding the real Qwen GGUF, the committed tiny ONNX
//! embedder with a generated digest-bearing manifest, and a broken ONNX
//! target. Shared by the in-process and the authenticated-IPC tests.
//!
//! A missing fixture is reported as an explicit `NOT RUN: <reason>` line,
//! never as a silent pass. `GG_CORE_REQUIRE_REAL_MODEL=1` makes a missing
//! GGUF panic (the existing convention); `GG_CORE_REQUIRE_ONNX_FIXTURE=1`
//! does the same for the ONNX fixture.

use std::path::{Path, PathBuf};

use crate::engine::gguf::test_fixture;

pub(crate) const GGUF: &str = "models/source.gguf";
pub(crate) const ONNX: &str = "models/tiny-embedder/model.onnx";
pub(crate) const BROKEN: &str = "models/broken-embedder/model.onnx";
/// Width of the committed tiny embedder (`scripts/gen_onnx_fixture.py`).
pub(crate) const ONNX_DIM: usize = 8;
/// Set to `1` to make a missing ONNX fixture a failure.
pub(crate) const REQUIRE_ONNX_ENV: &str = "GG_CORE_REQUIRE_ONNX_FIXTURE";

/// The staged base path; the directory is removed on drop.
pub(crate) struct Staged {
    _dir: tempfile::TempDir,
    pub(crate) base: PathBuf,
}

/// The committed tiny embedder directory, or `None` (NOT RUN).
fn onnx_fixture(test: &str) -> Option<PathBuf> {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/models/onnx/tiny-embedder");
    if dir.join("model.onnx").is_file() && dir.join("tokenizer.json").is_file() {
        return Some(dir);
    }
    let required = std::env::var(REQUIRE_ONNX_ENV).as_deref() == Ok("1");
    assert!(
        !required,
        "{REQUIRE_ONNX_ENV}=1 but no ONNX fixture at {dir:?}"
    );
    eprintln!("NOT RUN: {test}: committed ONNX fixture missing at {dir:?}");
    None
}

/// Stage a fixture under the private base without modifying the original.
fn link_or_copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().expect("parent")).expect("model dir");
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).expect("copy fixture");
    }
}

/// An ONNX embedder directory with its model-specific, digest-bearing
/// manifest. `graph: None` stages bytes that are not an ONNX graph.
fn stage_onnx(base: &Path, rel: &str, graph: Option<&Path>, tokenizer: &Path) {
    let model = base.join(rel);
    match graph {
        Some(graph) => link_or_copy(graph, &model),
        None => {
            std::fs::create_dir_all(model.parent().expect("parent")).expect("model dir");
            std::fs::write(&model, b"this is not an onnx graph").expect("broken graph");
        }
    }
    link_or_copy(tokenizer, &model.with_file_name("tokenizer.json"));
    let sha = crate::models::integrity::file_sha256_hex(&model).expect("digest");
    let size = std::fs::metadata(&model).expect("size").len();
    let manifest = format!(
        r#"{{"model_id":"tiny-embedder","name":"tiny-embedder","version":"1.0.0",
        "capabilities":["embedding"],"sha256":"{sha}","size_bytes":{size},
        "architecture":"onnx","license":"MIT"}}"#
    );
    std::fs::write(model.with_file_name("model.onnx.manifest.json"), manifest).expect("manifest");
}

/// Both fixtures staged, or `None` after printing why the test did not run.
pub(crate) fn staged(test: &str) -> Option<Staged> {
    let Some(gguf) = test_fixture::real_model() else {
        eprintln!("NOT RUN: {test}: real GGUF fixture missing");
        return None;
    };
    let onnx = onnx_fixture(test)?;
    let dir = tempfile::tempdir().expect("private base");
    let base = std::fs::canonicalize(dir.path()).expect("canonical base");
    link_or_copy(gguf, &base.join(GGUF));
    let tokenizer = onnx.join("tokenizer.json");
    stage_onnx(&base, ONNX, Some(&onnx.join("model.onnx")), &tokenizer);
    stage_onnx(&base, BROKEN, None, &tokenizer);
    Some(Staged { _dir: dir, base })
}
