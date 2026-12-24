//! `adaptive_status_request`: authentication refusal and wire shape.

use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::ipc::protocol_adaptive_types::ADAPTIVE_STATUS_FEATURE;

const TOKEN: &str = "adaptive-status-test-token";

fn runtime() -> crate::Runtime {
    crate::Runtime::new(crate::RuntimeConfig {
        auth_token: TOKEN.into(),
        ..Default::default()
    })
}

#[tokio::test]
async fn unauthenticated_or_invalid_sessions_are_refused() {
    let rt = runtime();
    let refused = rt.ipc_handler.adaptive_status(None).await;
    assert!(
        matches!(refused, Err(HandlerError::NotAuthenticated)),
        "{refused:?}"
    );
    let forged = SessionToken("not-a-session-token".into());
    let refused = rt.ipc_handler.adaptive_status(Some(&forged)).await;
    assert!(matches!(refused, Err(HandlerError::Auth(_))), "{refused:?}");
}

#[tokio::test]
async fn an_authenticated_session_reads_the_status() {
    let rt = runtime();
    let session = rt.ipc_handler.auth.authenticate(TOKEN).await.unwrap();
    // The process-wide cell may hold another test's policy; only the
    // read itself is asserted here.
    assert!(rt.ipc_handler.adaptive_status(Some(&session)).await.is_ok());
}

#[test]
fn unconfigured_status_has_the_minimal_shape() {
    let cell = AdaptiveStatusCell::new();
    let body = adaptive_status_response(&cell, Instant::now());
    let wire = serde_json::to_value(&body).unwrap();
    assert_eq!(
        wire,
        json!({ "enabled": false, "tiers": [], "cooldown_remaining_ms": 0 })
    );
}

#[test]
fn configured_status_carries_ids_reason_and_cooldown_only() {
    use crate::models::adaptive_controller::Hold;
    use crate::models::adaptive_executor::StepOutcome;
    let cell = AdaptiveStatusCell::new();
    let tiers = vec!["low".to_string(), "high".to_string()];
    cell.configure(true, tiers, Duration::from_millis(500));
    let now = Instant::now();
    cell.record_step(&StepOutcome::Held(Hold::Dwell), Some("low".into()), now);
    let wire = serde_json::to_value(adaptive_status_response(&cell, now)).unwrap();
    assert_eq!(wire["enabled"], json!(true));
    assert_eq!(wire["tiers"], json!(["low", "high"]));
    assert_eq!(wire["current_tier"], json!("low"));
    assert_eq!(wire["last_decision"], json!("dwell"));
    assert!(wire.get("last_switch").is_none());
    let keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in keys {
        assert!(
            !key.contains("path") && !key.contains("sha"),
            "status must not disclose paths or digests: {key}"
        );
    }
}

/// An older client shape (or a future daemon with extra keys) still parses.
#[test]
fn response_parses_with_missing_optional_or_unknown_keys() {
    let minimal: AdaptiveStatusResponse =
        serde_json::from_value(json!({ "enabled": false })).unwrap();
    assert!(minimal.tiers.is_empty() && minimal.last_switch.is_none());
    let extra: Value = json!({
        "enabled": true, "tiers": ["a"], "cooldown_remaining_ms": 5,
        "last_switch": { "to_tier": "a", "outcome": "refused", "at_unix_ms": 1 },
        "future_field": 1
    });
    let parsed: AdaptiveStatusResponse = serde_json::from_value(extra).unwrap();
    assert_eq!(parsed.last_switch.unwrap().outcome, "refused");
    assert_eq!(ADAPTIVE_STATUS_FEATURE, "adaptive_status_v1");
}

/// Through `process` (the `handler.rs` dispatch arm): an unauthenticated
/// frame is refused, an authenticated one answers the status, and the
/// feature is advertised in `handshake_ack`.
#[tokio::test]
async fn dispatched_frame_requires_auth_and_feature_is_advertised() {
    use crate::ipc::protocol::{decode_message, IpcMessage};
    let rt = runtime();
    let request = br#"{"type":"adaptive_status_request"}"#;
    let refused = rt.ipc_handler.process(request, None).await;
    assert!(matches!(refused, Err(HandlerError::NotAuthenticated)));
    let session = rt.ipc_handler.auth.authenticate(TOKEN).await.unwrap();
    let process = rt.ipc_handler.process(request, Some(&session)).await;
    let (bytes, _) = process.expect("authenticated status");
    let reply = decode_message(&bytes).unwrap();
    let is_status = matches!(reply, IpcMessage::AdaptiveStatusResponse(_));
    assert!(is_status, "{reply:?}");
    let features = super::super::handler_selection::handshake_features();
    assert!(features.iter().any(|f| f == ADAPTIVE_STATUS_FEATURE));
}
