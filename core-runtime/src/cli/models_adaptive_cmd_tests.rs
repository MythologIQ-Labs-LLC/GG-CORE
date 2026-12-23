//! `models adaptive-status` decoding, feature check and formatting.

use super::*;

#[test]
fn request_frame_is_the_fixed_authenticated_tag() {
    let value: Value = serde_json::from_slice(REQUEST).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "type": "adaptive_status_request" })
    );
}

#[test]
fn missing_feature_is_refused_before_sending() {
    let err = ensure_adaptive_feature(&["typed_inference_v1".into()]).unwrap_err();
    assert!(matches!(err, CliError::Protocol(m) if m.contains("adaptive_status_v1")));
    assert!(ensure_adaptive_feature(&[ADAPTIVE_STATUS_FEATURE.into()]).is_ok());
}

#[test]
fn response_and_error_replies_decode() {
    let reply = br#"{"type":"adaptive_status_response","enabled":true,"tiers":["a","b"],
        "current_tier":"a","last_decision":"steady","cooldown_remaining_ms":0}"#;
    let status = decode_adaptive_reply(reply).unwrap();
    assert!(status.enabled);
    assert_eq!(status.current_tier.as_deref(), Some("a"));
    let error = br#"{"type":"error","code":401,"message":"Not authenticated"}"#;
    let err = decode_adaptive_reply(error).unwrap_err();
    assert!(matches!(err, CliError::Protocol(m) if m.contains("401")));
    let other = br#"{"type":"models_response","models":[],"total_memory_bytes":0}"#;
    assert!(decode_adaptive_reply(other).is_err());
}

#[test]
fn format_shows_none_for_unknown_fields() {
    let status: AdaptiveStatusResponse =
        serde_json::from_value(serde_json::json!({ "enabled": false })).unwrap();
    let text = format_status(&status);
    assert!(text.contains("disabled"));
    assert!(text.contains("current tier:       (none)"));
    assert!(text.contains("cooldown remaining: 0 ms"));
}

#[tokio::test]
async fn extra_arguments_are_a_usage_error() {
    assert_eq!(run(&["--bogus".to_string()], "unused").await, 2);
}

#[test]
fn a_rollback_cause_is_shown_only_when_present() {
    let reply = br#"{"type":"adaptive_status_response","enabled":true,"tiers":["low","high"],
        "last_switch":{"to_tier":"high","outcome":"rolled_back_unverified","at_unix_ms":5},
        "last_switch_cause":"target_hash_mismatch","cooldown_remaining_ms":0}"#;
    let status = decode_adaptive_reply(reply).unwrap();
    let text = format_status(&status);
    assert!(
        text.contains("high -> rolled_back_unverified at unix_ms 5 (cause: target_hash_mismatch)")
    );
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["last_switch_cause"], "target_hash_mismatch");
    let plain = br#"{"type":"adaptive_status_response","enabled":true,
        "last_switch":{"to_tier":"high","outcome":"refused","at_unix_ms":5}}"#;
    let text = format_status(&decode_adaptive_reply(plain).unwrap());
    assert!(text.contains("high -> refused at unix_ms 5\n"), "{text}");
}

#[test]
fn memory_readings_and_the_trigger_are_shown_only_when_present() {
    let reply = br#"{"type":"adaptive_status_response","enabled":true,"tiers":["low","high"],
        "last_decision":"memory_backoff","cooldown_remaining_ms":0,
        "last_switch":{"to_tier":"low","outcome":"loaded_unverified","at_unix_ms":5},
        "last_switch_trigger":"host_memory_low",
        "host_available_bytes":4096,"device_free_bytes":512,"memory_low_ms":0}"#;
    let status = decode_adaptive_reply(reply).unwrap();
    let text = format_status(&status);
    assert!(
        text.contains("low -> loaded_unverified at unix_ms 5 (trigger: host_memory_low)\n"),
        "{text}"
    );
    assert!(text.contains("last decision:      memory_backoff"));
    assert!(text.contains("\nhost available:     4096 bytes"), "{text}");
    assert!(text.contains("\ndevice free:        512 bytes"), "{text}");
    assert!(text.ends_with("\nmemory low for:     0 ms"), "{text}");
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["last_switch_trigger"], "host_memory_low");
    assert_eq!(json["memory_low_ms"], 0);

    let plain = br#"{"type":"adaptive_status_response","enabled":true,"cooldown_remaining_ms":7}"#;
    let text = format_status(&decode_adaptive_reply(plain).unwrap());
    assert!(text.ends_with("cooldown remaining: 7 ms"), "{text}");
    assert!(!text.contains("trigger") && !text.contains("host available"));
}

#[test]
fn a_cause_and_a_trigger_are_shown_together() {
    let reply = br#"{"type":"adaptive_status_response","enabled":true,
        "last_switch":{"to_tier":"high","outcome":"rolled_back_unverified","at_unix_ms":5},
        "last_switch_cause":"target_hash_mismatch","last_switch_trigger":"queue_idle"}"#;
    let text = format_status(&decode_adaptive_reply(reply).unwrap());
    assert!(
        text.contains("at unix_ms 5 (cause: target_hash_mismatch) (trigger: queue_idle)"),
        "{text}"
    );
}
