//! Deterministic growth and mutation during an asset read (#50 gap 3).
//! Scripted sources change length or bytes between the size check and the
//! end of hashing; every case must refuse with the asset's index.

use std::io::Write;

use sha2::{Digest, Sha256};

use super::*;
use crate::models::integrity::Scripted;

const BYTES: &[u8] = b"fixture weights";

fn weights_asset() -> Asset {
    Asset {
        role: AssetRole::Weights,
        path: "models/w.gguf".into(),
        size_bytes: BYTES.len() as u64,
        sha256: hex::encode(Sha256::digest(BYTES)),
    }
}

fn len() -> u64 {
    BYTES.len() as u64
}

#[test]
fn unchanged_source_verifies() {
    let source = Scripted::new(&[&BYTES[..4], &BYTES[4..]], &[len()]);
    assert_eq!(verify_stream(source, &weights_asset(), 3), Ok(()));
}

#[test]
fn growth_between_size_check_and_read_is_a_size_mismatch() {
    let source = Scripted::new(&[BYTES, b"appended"], &[len(), len()]);
    assert_eq!(
        verify_stream(source, &weights_asset(), 3),
        Err(ArtifactSetError::SizeMismatch(3))
    );
}

#[test]
fn growth_after_hashing_is_a_size_mismatch() {
    let source = Scripted::new(&[BYTES], &[len(), len() + 8]);
    assert_eq!(
        verify_stream(source, &weights_asset(), 0),
        Err(ArtifactSetError::SizeMismatch(0))
    );
}

#[test]
fn truncation_during_read_is_a_size_mismatch() {
    let source = Scripted::new(&[&BYTES[..4]], &[len(), 4]);
    assert_eq!(
        verify_stream(source, &weights_asset(), 1),
        Err(ArtifactSetError::SizeMismatch(1))
    );
}

#[test]
fn same_length_mutation_during_read_is_a_digest_mismatch() {
    let mut mutated = BYTES[4..].to_vec();
    mutated[0] ^= 0xff;
    let source = Scripted::new(&[&BYTES[..4], &mutated], &[len(), len()]);
    assert_eq!(
        verify_stream(source, &weights_asset(), 2),
        Err(ArtifactSetError::AssetDigestMismatch(2))
    );
}

/// The full verifier over a real staged file that another handle appends
/// to after the inventory was written: refused, never a stale digest.
#[test]
fn real_asset_grown_after_inventory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    let file = dir.path().join("models/w.gguf");
    std::fs::write(&file, BYTES).unwrap();
    let loader = ModelLoader::new(dir.path().to_path_buf());
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "assets": [{
            "role": "weights", "path": "models/w.gguf",
            "size_bytes": len(), "sha256": hex::encode(Sha256::digest(BYTES))
        }]
    }))
    .unwrap();
    let pin = hex::encode(Sha256::digest(&manifest));
    assert!(verify_artifact_set(&loader, &manifest, &pin).is_ok());
    let mut writer = std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap();
    writer.write_all(b"appended").unwrap();
    drop(writer);
    assert_eq!(
        verify_artifact_set(&loader, &manifest, &pin),
        Err(ArtifactSetError::SizeMismatch(0))
    );
}
