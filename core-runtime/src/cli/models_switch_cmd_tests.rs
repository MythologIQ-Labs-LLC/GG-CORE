//! WS2: `models switch` argument parsing, operation-ID handling, the phase
//! to exit-code contract and the status identity check. No daemon needed.

use super::args::MAX_STATUS_WAIT_MS;
use super::*;

fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

const OP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn switch_parses_positionals_defaults_and_flags_in_any_order() {
    let plain = parse_switch_args(&argv(&["a", "7", "models/e.onnx", "e"])).unwrap();
    assert_eq!(
        plain,
        SwitchArgs {
            from_id: "a".into(),
            expected_handle: 7,
            to_path: "models/e.onnx".into(),
            to_id: "e".into(),
            wait_ms: DEFAULT_SWITCH_WAIT_MS,
            operation_id: None,
            artifact_pin: None,
        }
    );
    let flagged = argv(&[
        "--operation-id",
        OP,
        "a",
        "7",
        "--wait-ms",
        "1500",
        "p",
        "b",
    ]);
    let parsed = parse_switch_args(&flagged).unwrap();
    assert_eq!((parsed.wait_ms, parsed.to_path.as_str()), (1500, "p"));
    assert_eq!(parsed.operation_id.as_deref(), Some(OP));
}

#[test]
fn switch_refuses_bad_arity_handles_and_waits() {
    for bad in [
        argv(&["a", "7", "p"]),
        argv(&["a", "7", "p", "b", "extra"]),
        argv(&["a", "0", "p", "b"]),
        argv(&["a", "-1", "p", "b"]),
        argv(&["a", "seven", "p", "b"]),
        argv(&["a", "7", "p", "b", "--wait-ms", "0"]),
        argv(&["a", "7", "p", "b", "--wait-ms", "120001"]),
        argv(&["a", "7", "p", "b", "--wait-ms"]),
        argv(&["a", "7", "p", "b", "--wait-ms", "1", "--wait-ms", "2"]),
    ] {
        assert!(parse_switch_args(&bad).is_err(), "{bad:?}");
    }
    assert!(parse_switch_args(&argv(&["a", "7", "p", "b", "--wait-ms", "120000"])).is_ok());
}

/// S9: there is no release-policy option to select drain-before-unload.
#[test]
fn switch_has_no_release_policy_option() {
    for flag in [
        "--policy",
        "--drain",
        "--drain-before-unload",
        "--release-policy",
    ] {
        let args = argv(&["a", "7", "p", "b", flag, "drain_before_unload"]);
        let err = parse_switch_args(&args).unwrap_err();
        assert!(err.contains("unknown option"), "{err}");
    }
}

#[test]
fn operation_ids_must_be_64_lowercase_hex() {
    assert!(validate_operation_id(OP).is_ok());
    for bad in [
        OP.to_uppercase(),
        OP[..63].to_string(),
        format!("{OP}0"),
        "g".repeat(64),
        String::new(),
    ] {
        assert!(validate_operation_id(&bad).is_err(), "{bad}");
        let args = argv(&["a", "7", "p", "b", "--operation-id", bad.as_str()]);
        assert!(parse_switch_args(&args).is_err());
        assert!(parse_status_args(&argv(&[bad.as_str()])).is_err());
    }
}

#[test]
fn generated_operation_ids_are_valid_and_unpredictable() {
    let (a, b) = (generate_operation_id(), generate_operation_id());
    assert!(validate_operation_id(&a).is_ok(), "{a}");
    assert!(validate_operation_id(&b).is_ok(), "{b}");
    assert_ne!(a, b);
}

#[test]
fn status_parses_one_id_and_a_bounded_wait() {
    let one = parse_status_args(&argv(&[OP])).unwrap();
    assert_eq!((one.operation_id.as_str(), one.wait_ms), (OP, 0));
    let waited = parse_status_args(&argv(&[OP, "--wait-ms", "2000"])).unwrap();
    assert_eq!(waited.wait_ms, 2000);
    let over = (MAX_STATUS_WAIT_MS + 1).to_string();
    assert!(parse_status_args(&argv(&[OP, "--wait-ms", over.as_str()])).is_err());
    assert!(parse_status_args(&argv(&[])).is_err());
    assert!(parse_status_args(&argv(&[OP, OP])).is_err());
}

#[test]
fn every_phase_has_its_documented_exit_code_and_wire_name() {
    let table = [
        (ModelSwitchPhase::LoadedUnverified, 0),
        (ModelSwitchPhase::Refused, 1),
        (ModelSwitchPhase::Running, 3),
        (ModelSwitchPhase::ReleasePending, 4),
        (ModelSwitchPhase::RolledBackUnverified, 5),
        (ModelSwitchPhase::RollbackFailed, 6),
        (ModelSwitchPhase::Unknown, 7),
    ];
    for (phase, code) in table {
        assert_eq!(phase_exit_code(phase), code, "{phase:?}");
        let wire = serde_json::to_value(phase).unwrap();
        assert_eq!(wire.as_str(), Some(phase_name(phase)));
    }
}

#[test]
fn status_replies_must_name_the_requested_operation() {
    let ours = ModelSwitchStatusResponse::new(OP.into(), "a".into(), "b".into());
    let reply = IpcMessage::ModelSwitchStatusResponse(ours.clone());
    assert_eq!(poll::status_of(reply, OP), Ok(ours.clone()));
    let first = IpcMessage::ModelSwitchResponse(ours);
    assert!(poll::status_of(first, OP).is_ok());
    let other = ModelSwitchStatusResponse::new("f".repeat(64), "a".into(), "b".into());
    let reply = IpcMessage::ModelSwitchStatusResponse(other);
    assert_eq!(poll::status_of(reply, OP), Err(1));
    let error = IpcMessage::Error {
        code: 409,
        message: "operation_id was already used".into(),
    };
    assert_eq!(poll::status_of(error, OP), Err(1));
}

#[test]
fn poll_budget_covers_two_loads_and_two_waits_and_is_bounded() {
    let load = crate::cli::models_lifecycle_cmd::LOAD_RESPONSE_TIMEOUT;
    assert!(switch_poll_budget(1_000) > load * 2);
    assert_eq!(
        switch_poll_budget(u64::MAX),
        switch_poll_budget(MAX_SWITCH_WAIT_MS)
    );
}

#[test]
fn flag_u64_moved_from_main_keeps_its_contract() {
    let args = argv(&["models", "unload", "m", "--wait-ms", "250"]);
    assert_eq!(flag_u64(&args, "--wait-ms"), Ok(Some(250)));
    assert_eq!(flag_u64(&argv(&["m"]), "--wait-ms"), Ok(None));
    assert!(flag_u64(&argv(&["--wait-ms"]), "--wait-ms").is_err());
    assert!(flag_u64(&argv(&["--wait-ms", "x"]), "--wait-ms").is_err());
}

#[test]
fn switch_pin_flags_parse_together_or_are_refused() {
    let sha = "cd".repeat(32);
    let pinned = argv(&[
        "a",
        "7",
        "models/b.gguf",
        "b",
        "--artifact-manifest",
        "models/set.json",
        "--artifact-sha256",
        sha.as_str(),
    ]);
    let parsed = parse_switch_args(&pinned).unwrap();
    let pin = parsed.artifact_pin.expect("pin parsed");
    assert_eq!(
        (pin.manifest_path.as_str(), pin.sha256.as_str()),
        ("models/set.json", sha.as_str())
    );
    let half = argv(&["a", "7", "p", "b", "--artifact-manifest", "models/set.json"]);
    assert!(parse_switch_args(&half).is_err());
    let bad = argv(&[
        "a",
        "7",
        "p",
        "b",
        "--artifact-manifest",
        "m",
        "--artifact-sha256",
        "Z",
    ]);
    assert!(parse_switch_args(&bad).is_err());
}
