//! Pure memory rules of the adaptive controller (#137, sidecar of
//! `adaptive_controller.rs`, Section 4 Razor). No I/O, no clock, no locks:
//! the executor supplies the readings and the streaks it kept.
//!
//! Advisory only. An enabled gate with an unknown reading never steps up; a
//! reading never blocks a step down. A policy without `host_memory` and
//! `vram` takes none of these paths.

use std::time::{Duration, Instant};

use super::direction::{direction_explained, Step, SwitchTrigger};
use super::ModelHandle;
use super::{AdaptiveSelectionPolicy, AdaptiveSignals, AdaptiveState, EvidenceRecord, Hold};

/// Host availability below `low_bytes`, on every sample since `since`, for
/// exactly this resident instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LowStreak {
    pub(crate) handle: ModelHandle,
    pub(crate) since: Instant,
    pub(crate) samples: u32,
}

/// Every enabled step-up size check passed, on every sample since `since`,
/// for exactly this resident instance and target tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RoomStreak {
    pub(crate) handle: ModelHandle,
    pub(crate) target: usize,
    pub(crate) since: Instant,
    pub(crate) samples: u32,
}

/// Memory readings and executor memory at one evaluation. The default (no
/// reading, no streak, no backoff) is what a policy without memory gates
/// always sees.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MemoryInputs {
    pub(crate) host_available: Option<u64>,
    /// Device free memory less its reserve; `None` when not read or unknown.
    pub(crate) device_free: Option<u64>,
    /// The daemon's resolved GPU layer count; `None` when it did not resolve.
    pub(crate) gpu_layers: Option<u32>,
    pub(crate) low: Option<LowStreak>,
    pub(crate) room: Option<RoomStreak>,
    /// A tier a step up must not target for one window after the instant.
    pub(crate) backoff: Option<(usize, Instant)>,
}

/// At least two samples spanning at least `hold`.
fn sustained(since: Instant, samples: u32, now: Instant, hold: Duration) -> bool {
    samples >= 2 && now.saturating_duration_since(since) >= hold
}

/// `tier` is backed off: a step up must not target it for one window.
fn backed_off(
    policy: &AdaptiveSelectionPolicy,
    backoff: Option<(usize, Instant)>,
    tier: usize,
    now: Instant,
) -> bool {
    backoff.is_some_and(|(avoid, at)| {
        avoid == tier && now.saturating_duration_since(at) < policy.window()
    })
}

/// An idle step up from `current` could be decided at this evaluation as
/// far as the cheap gates show: the queue signals choose it, dwell and
/// cooldown are over and its target is not backed off. Only then is a
/// device reading worth its cost.
pub(crate) fn idle_step_up_open(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    signals: &AdaptiveSignals,
    handle: ModelHandle,
    current: usize,
) -> bool {
    let now = signals.now;
    let since = |at: Instant| now.saturating_duration_since(at);
    let resting = since(state.entered) < policy.dwell()
        || state
            .last_attempt()
            .is_some_and(|at| since(at) < policy.cooldown());
    let deferred = state.deferred_for(handle, now, policy.window());
    match direction_explained(policy, *signals, current, deferred) {
        Ok((target, SwitchTrigger::QueueIdle)) => {
            !resting && !backed_off(policy, signals.memory.backoff, target, now)
        }
        _ => false,
    }
}

/// A device reading is worth taking: the gate applies and the resolved
/// layer count is the one the operator measured at.
pub(crate) fn device_read_wanted(
    policy: &AdaptiveSelectionPolicy,
    gpu_layers: Option<u32>,
) -> bool {
    let measured = policy.vram.as_ref().map(|vram| vram.measured_gpu_layers);
    policy.vram_applies(gpu_layers) && gpu_layers.is_some() && gpu_layers == measured
}

/// Size checks of every enabled gate for a step from `current` to `target`
/// on this evaluation's readings (no streak, no backoff).
pub(crate) fn room_check(
    policy: &AdaptiveSelectionPolicy,
    memory: &MemoryInputs,
    current: usize,
    target: usize,
    next: &EvidenceRecord,
) -> Result<(), Hold> {
    host_room(policy, memory, next)?;
    device_room(policy, memory, current, target)
}

/// No credit for the resident's bytes: its file-backed pages may already
/// count as available, so a credit would count them twice.
fn host_room(
    policy: &AdaptiveSelectionPolicy,
    memory: &MemoryInputs,
    next: &EvidenceRecord,
) -> Result<(), Hold> {
    let Some(host) = &policy.host_memory else {
        return Ok(());
    };
    let available = memory.host_available.ok_or(Hold::HostMemoryUnknown)?;
    let need = next
        .resident_memory_bytes
        .checked_add(next.working_memory_bytes)
        .and_then(|bytes| bytes.checked_add(host.margin_bytes));
    match need {
        Some(need) if available >= host.low_bytes && available >= need => Ok(()),
        _ => Err(Hold::HostMemory),
    }
}

/// The delta between the tiers' measured bytes cancels the per-process
/// baseline. Order: unresolved layers unknown, zero layers off, a layer
/// count other than the measured one unknown, then the reading.
fn device_room(
    policy: &AdaptiveSelectionPolicy,
    memory: &MemoryInputs,
    current: usize,
    target: usize,
) -> Result<(), Hold> {
    let Some(vram) = &policy.vram else {
        return Ok(());
    };
    if !policy.vram_applies(memory.gpu_layers) {
        return Ok(());
    }
    if !device_read_wanted(policy, memory.gpu_layers) {
        return Err(Hold::DeviceMemoryUnknown);
    }
    let measured = |tier: usize| policy.tiers.get(tier).and_then(|t| t.vram_bytes);
    let (Some(free), Some(now), Some(next)) =
        (memory.device_free, measured(current), measured(target))
    else {
        return Err(Hold::DeviceMemoryUnknown);
    };
    match next.saturating_sub(now).checked_add(vram.margin_bytes) {
        Some(need) if free >= need => Ok(()),
        _ => Err(Hold::DeviceMemory),
    }
}

/// Gate for a queue-idle step up; every other trigger and every policy
/// with no memory gate that applies on this daemon (none configured, or
/// only `vram` at zero GPU layers) passes untouched. The per-tier backoff
/// first (it holds whatever the readings say), then size, then the
/// sustained streak.
pub(super) fn step_up_gate(
    policy: &AdaptiveSelectionPolicy,
    signals: &AdaptiveSignals,
    handle: ModelHandle,
    step: Step,
    next: &EvidenceRecord,
) -> Result<(), Hold> {
    let (memory, now) = (&signals.memory, signals.now);
    if step.trigger != SwitchTrigger::QueueIdle || !policy.gates_apply(memory.gpu_layers) {
        return Ok(());
    }
    if backed_off(policy, memory.backoff, step.target, now) {
        return Err(Hold::MemoryBackoff);
    }
    room_check(policy, memory, step.current, step.target, next)?;
    let hold = policy.room_hold(memory.gpu_layers);
    let settled = memory.room.is_some_and(|room| {
        room.handle == handle
            && room.target == step.target
            && sustained(room.since, room.samples, now, hold)
    });
    if settled {
        Ok(())
    } else {
        Err(Hold::MemorySettling)
    }
}

/// The memory step down, when the low streak of this resident has been
/// sustained for `low_hold_ms`: one tier down, or `AtBottomTier`. `None`
/// when no host gate is set or the streak is not (yet) sustained.
pub(super) fn low_step_down(
    policy: &AdaptiveSelectionPolicy,
    signals: &AdaptiveSignals,
    handle: ModelHandle,
    current: usize,
) -> Option<Result<usize, Hold>> {
    let hold = Duration::from_millis(policy.host_memory.as_ref()?.low_hold_ms);
    let low = signals.memory.low?;
    if low.handle != handle || !sustained(low.since, low.samples, signals.now, hold) {
        return None;
    }
    Some(current.checked_sub(1).ok_or(Hold::AtBottomTier))
}

/// A memory step down must strictly shrink the measured host footprint.
pub(super) fn frees_memory(now: &EvidenceRecord, next: &EvidenceRecord) -> bool {
    let footprint = |record: &EvidenceRecord| {
        record
            .resident_memory_bytes
            .saturating_add(record.working_memory_bytes)
    };
    footprint(next) < footprint(now)
}

#[cfg(test)]
#[path = "adaptive_memory_gate_tests.rs"]
mod tests;
