//! The start-up memory context (model-free): what a policy resolves and
//! reads before the first evaluation, with an injected layer resolver and a
//! counting fake readings source.

use serde_json::Value;

use super::{memory_context, StartWarning};
use crate::models::adaptive_controller::memory_gate::device_read_wanted;
use crate::models::adaptive_executor::readings::SharedReadings;
use crate::models::adaptive_test_fixtures::memory::FakeReadings;
use crate::models::adaptive_test_fixtures::{
    policy, policy_value, three_tiers, with_host_memory, with_vram,
};

fn legacy() -> Value {
    policy_value(three_tiers())
}

/// The context for `value` when the resolver answers `layers`, and the
/// `(host, device)` reading calls it made.
fn started(
    value: &Value,
    host: Option<u64>,
    layers: Option<u32>,
) -> (Option<u32>, Vec<StartWarning>, (usize, usize)) {
    let fake = FakeReadings::new(host, Some(1));
    let shared: SharedReadings = fake.clone();
    let (gpu_layers, warnings) = memory_context(&policy(value), &shared, || layers);
    (gpu_layers, warnings, fake.calls())
}

#[test]
fn a_legacy_policy_resolves_nothing_and_reads_nothing_at_start() {
    let fake = FakeReadings::new(None, None);
    let shared: SharedReadings = fake.clone();
    let unresolved = || -> Option<u32> { panic!("a legacy policy must not resolve layers") };
    let context = memory_context(&policy(&legacy()), &shared, unresolved);
    assert_eq!(context, (None, Vec::new()));
    assert_eq!(fake.calls(), (0, 0));
}

#[test]
fn a_host_only_policy_reads_the_host_once_and_resolves_no_layers() {
    let fake = FakeReadings::new(Some(1), None);
    let shared: SharedReadings = fake.clone();
    let unresolved = || -> Option<u32> { panic!("no vram gate: no layer resolution") };
    let host_only = policy(&with_host_memory(legacy()));
    assert_eq!(
        memory_context(&host_only, &shared, unresolved),
        (None, Vec::new())
    );
    assert_eq!(fake.calls(), (1, 0));
    let (_, warnings, calls) = started(&with_host_memory(legacy()), None, Some(99));
    assert_eq!(warnings, vec![StartWarning::HostUnreadable]);
    assert_eq!(calls, (1, 0));
}

#[test]
fn the_resolved_layer_count_is_kept_and_a_resolver_error_is_unknown() {
    let vram = with_vram(legacy());
    assert_eq!(
        started(&vram, None, Some(99)),
        (Some(99), Vec::new(), (0, 0))
    );
    let (gpu_layers, warnings, calls) = started(&vram, None, None);
    assert_eq!(gpu_layers, None, "a resolver error stays unknown");
    assert_eq!(warnings, vec![StartWarning::LayerMismatch]);
    assert_eq!(calls, (0, 0));
    assert!(!device_read_wanted(&policy(&vram), gpu_layers));
    assert!(policy(&vram).gates_apply(gpu_layers), "unknown still holds");
}

#[test]
fn a_layer_mismatch_warns_and_leads_to_an_unknown_device_reading() {
    let vram = with_vram(with_host_memory(legacy()));
    let (gpu_layers, warnings, calls) = started(&vram, Some(1), Some(98));
    assert_eq!(gpu_layers, Some(98));
    assert_eq!(warnings, vec![StartWarning::LayerMismatch]);
    assert_eq!(calls, (1, 0), "the device is never read at start");
    assert!(!device_read_wanted(&policy(&vram), gpu_layers));
    assert!(policy(&vram).vram_applies(gpu_layers));
}

#[test]
fn a_zero_layer_daemon_warns_of_nothing_and_reads_no_device_at_start() {
    let vram = with_vram(legacy());
    assert_eq!(started(&vram, None, Some(0)), (Some(0), Vec::new(), (0, 0)));
    assert!(!policy(&vram).gates_apply(Some(0)), "the vram gate is off");
}
