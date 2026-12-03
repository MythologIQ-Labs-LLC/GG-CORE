//! Artifact-pin wire fields: validation and old/new shape compatibility.

use serde_json::{json, Value};

use super::*;
use crate::ipc::protocol::{decode_message, encode_message, IpcMessage};

fn sha() -> String {
    "ab".repeat(32)
}

fn switch() -> ModelSwitchRequest {
    let op = "c".repeat(64);
    ModelSwitchRequest::new(op, "a".into(), 3, "models/b.gguf".into(), "b".into(), 1_000)
}

#[test]
fn pin_requires_both_fields_and_a_lowercase_digest() {
    assert_eq!(artifact_pin(None, None), Ok(None));
    let pin = artifact_pin(Some("models/set.json"), Some(&sha())).unwrap();
    assert_eq!(
        pin,
        Some(ArtifactPin {
            manifest_path: "models/set.json".into(),
            sha256: sha(),
        })
    );
    let upper = sha().to_ascii_uppercase();
    let long = "m".repeat(MAX_ARTIFACT_MANIFEST_PATH_BYTES + 1);
    let refused: [(Option<&str>, Option<&str>); 6] = [
        (Some("models/set.json"), None),
        (None, Some("ab")),
        (Some(""), Some("ab")),
        (Some("models/set.json"), Some(upper.as_str())),
        (Some("models/a\0b"), Some("ab")),
        (Some(long.as_str()), Some("ab")),
    ];
    for (manifest, digest) in refused {
        let digest = digest.map(|d| if d == "ab" { sha() } else { d.to_string() });
        assert!(
            artifact_pin(manifest, digest.as_deref()).is_err(),
            "{manifest:?} {digest:?}"
        );
    }
}

#[test]
fn old_load_request_parses_and_unpinned_load_keeps_the_old_shape() {
    let old = br#"{"type":"model_load_request","path":"models/a.gguf"}"#;
    let IpcMessage::ModelLoadRequest(request) = decode_message(old).unwrap() else {
        panic!("expected model_load_request")
    };
    assert_eq!(request.artifact_pin(), Ok(None));
    let plain = ModelLoadRequest {
        path: "models/a.gguf".into(),
        ..Default::default()
    };
    let wire = serde_json::to_value(&plain).unwrap();
    assert_eq!(wire, json!({ "path": "models/a.gguf" }));
}

#[test]
fn pinned_load_request_round_trips_and_parses_into_the_old_shape() {
    let pinned = ModelLoadRequest {
        path: "models/a.gguf".into(),
        model_id: Some("a".into()),
        artifact_manifest: Some("models/set.json".into()),
        artifact_set_sha256: Some(sha()),
    };
    let bytes = encode_message(&IpcMessage::ModelLoadRequest(pinned.clone())).unwrap();
    let IpcMessage::ModelLoadRequest(decoded) = decode_message(&bytes).unwrap() else {
        panic!("expected model_load_request")
    };
    assert_eq!(decoded, pinned);
    assert!(decoded.artifact_pin().unwrap().is_some());
    #[derive(serde::Deserialize)]
    struct OldLoad {
        path: String,
        model_id: Option<String>,
    }
    let old: OldLoad = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        (old.path.as_str(), old.model_id.as_deref()),
        ("models/a.gguf", Some("a"))
    );
}

#[test]
fn unpinned_switch_serializes_exactly_the_journaled_shape() {
    let wire = serde_json::to_value(switch()).unwrap();
    let keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(!keys.iter().any(|k| k.starts_with("artifact")), "{keys:?}");
    let old: Value = json!({
        "operation_id": "c".repeat(64), "from_id": "a", "expected_handle": 3,
        "to_path": "models/b.gguf", "to_id": "b", "release_wait_ms": 1000
    });
    let parsed: ModelSwitchRequest = serde_json::from_value(old).unwrap();
    assert_eq!(parsed, switch());
}

#[test]
fn pinned_switch_validates_and_round_trips() {
    let pinned = switch().with_artifact_pin("models/set.json".into(), sha());
    assert!(pinned.validate().is_ok());
    let text = serde_json::to_string(&pinned).unwrap();
    let decoded: ModelSwitchRequest = serde_json::from_str(&text).unwrap();
    assert_eq!(decoded, pinned);
    assert_eq!(
        decoded.artifact_pin().unwrap().map(|p| p.sha256),
        Some(sha())
    );
    let mut half = switch();
    half.artifact_manifest = Some("models/set.json".into());
    assert!(half.validate().is_err(), "half pin refused");
    let bad = switch().with_artifact_pin("models/set.json".into(), "zz".into());
    assert!(bad.validate().is_err());
}
