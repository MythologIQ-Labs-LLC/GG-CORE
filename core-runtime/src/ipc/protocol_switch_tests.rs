//! Cold-switch wire contract tests (sidecar of `protocol_switch_types.rs`).

use super::*;
#[test]
fn rejects_unbounded_or_ambiguous_transition_parameters() {
    let mut r = ModelSwitchRequest::new(
        "a".repeat(64),
        "a".into(),
        1,
        "models/b.gguf".into(),
        "b".into(),
        5000,
    );
    assert!(r.validate().is_ok());
    r.release_wait_ms = 120_001;
    assert!(r.validate().is_err());
    r.release_wait_ms = 5000;
    r.expected_handle = 0;
    assert!(r.validate().is_err());
    r.expected_handle = 1;
    r.operation_id = "not-secret".into();
    assert!(r.validate().is_err());
}

#[test]
fn status_lookup_requires_bounded_lowercase_operation_id() {
    let valid = ModelSwitchStatusRequest::new("a".repeat(64));
    assert!(valid.validate().is_ok());
    for invalid in [
        "A".repeat(64),
        "g".repeat(64),
        "a".repeat(65),
        String::new(),
    ] {
        assert!(ModelSwitchStatusRequest::new(invalid).validate().is_err());
    }
    let mut req = ModelSwitchRequest::new(
        "A".repeat(64),
        "source".into(),
        1,
        "models/b.gguf".into(),
        "b".into(),
        5000,
    );
    assert!(req.validate().is_err());
    req.operation_id = "a".repeat(64);
    assert!(req.validate().is_ok());
}

/// The WS2 fields are additive: a pre-WS2 client shape still parses a
/// new response, and a new client still parses a pre-WS2 response.
#[test]
fn target_fields_are_backward_compatible() {
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct PreWs2 {
        operation_id: String,
        phase: ModelSwitchPhase,
        ready: bool,
        from_id: String,
        to_id: String,
        to_handle: Option<u64>,
        detail: Option<String>,
    }
    let mut r = ModelSwitchStatusResponse::new("a".repeat(64), "a".into(), "e".into());
    r.phase = ModelSwitchPhase::LoadedUnverified;
    r.to_backend = Some("onnx".into());
    r.to_capabilities = Some(vec!["embedding".into()]);
    let wire = crate::ipc::protocol::encode_message(
        &crate::ipc::protocol::IpcMessage::ModelSwitchStatusResponse(r),
    )
    .unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    let old: PreWs2 = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(old.phase, ModelSwitchPhase::LoadedUnverified);
    let obj = value.as_object_mut().unwrap();
    obj.remove("to_backend");
    obj.remove("to_capabilities");
    let bytes = serde_json::to_vec(&value).unwrap();
    let decoded = crate::ipc::protocol::decode_message(&bytes).unwrap();
    let crate::ipc::protocol::IpcMessage::ModelSwitchStatusResponse(s) = decoded else {
        panic!("decoded {decoded:?}")
    };
    assert_eq!((s.to_backend, s.to_capabilities), (None, None));
}

#[test]
fn wire_roundtrip_does_not_claim_readiness() {
    let r = ModelSwitchStatusResponse::new("a".repeat(64), "a".into(), "b".into());
    let encoded = serde_json::to_string(&r).unwrap();
    let decoded: ModelSwitchStatusResponse = serde_json::from_str(&encoded).unwrap();
    assert_eq!(r, decoded);
    assert!(!decoded.ready);
    assert_eq!(decoded.phase, ModelSwitchPhase::Running);
}
