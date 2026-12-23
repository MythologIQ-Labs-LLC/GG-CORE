//! Executor memory for the adaptive memory gates (#137, sidecar of
//! `adaptive_executor.rs`, Section 4 Razor): the readings of one evaluation,
//! the streaks bound to what they measured and the per-tier backoff.
//!
//! A policy with no memory gate that applies on this daemon takes no
//! reading, keeps no streak and consults no backoff. Streaks restart on a
//! resident or target change, on an unknown or failing sample, on any early
//! return and after any attempt. The device is read only on an evaluation
//! that could decide an idle step up, and at most once per second. Nothing
//! here acts on another process.

use std::time::{Duration, Instant};

use super::{AdaptiveContext, AdaptiveSignals, EvidenceRecord, Hold, MemoryInputs, ModelHandle};
use super::{AdaptiveState, StepOutcome, SwitchOutcome, SwitchTrigger};
use crate::models::adaptive_controller::memory_gate::{
    device_read_wanted, idle_step_up_open, room_check, LowStreak, RoomStreak,
};
use crate::models::adaptive_policy::AdaptiveSelectionPolicy;

/// A device reading younger than this is reused, not taken again.
const DEVICE_READ_EVERY: Duration = Duration::from_secs(1);

/// The readings of the last evaluation, for the read-only status. A value
/// is `None` when its gate is off, it was not read, or it is unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MemoryReport {
    pub(crate) host_available_bytes: Option<u64>,
    pub(crate) device_free_bytes: Option<u64>,
    /// How long host availability has stayed below `low_bytes`.
    pub(crate) memory_low_ms: Option<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct MemoryState {
    low: Option<LowStreak>,
    room: Option<RoomStreak>,
    /// The tier a step up must avoid, and when that began.
    backoff: Option<(usize, Instant)>,
    /// The last device reading, the resident it was taken for and when.
    device: Option<(ModelHandle, Instant, Option<u64>)>,
    /// The one-time "device not readable" warning was logged.
    device_warned: bool,
    report: MemoryReport,
}

/// The resident tier, its step-up target and the target's evidence.
type UpStep<'e> = (usize, usize, &'e EvidenceRecord);

impl MemoryState {
    pub(crate) fn report(&self) -> MemoryReport {
        self.report
    }

    /// An evaluation that ended before any reading: forget, then hold.
    pub(super) fn unobserved(&mut self, hold: Hold) -> StepOutcome {
        self.reset();
        StepOutcome::Held(hold)
    }

    /// An evaluation that took no reading: forget streaks and readings.
    fn reset(&mut self) {
        (self.low, self.room, self.device) = (None, None, None);
        self.report = MemoryReport::default();
    }

    /// Device free memory for this resident: the reading of the last second
    /// when there is one, otherwise a new one taken off the async thread.
    async fn device_free(
        &mut self,
        ctx: &AdaptiveContext,
        handle: ModelHandle,
        now: Instant,
    ) -> Option<u64> {
        let fresh = |(of, at, _): &(ModelHandle, Instant, Option<u64>)| {
            *of == handle && now.saturating_duration_since(*at) < DEVICE_READ_EVERY
        };
        if let Some((_, _, free)) = self.device.filter(fresh) {
            return free;
        }
        let readings = std::sync::Arc::clone(&ctx.readings);
        let read = tokio::task::spawn_blocking(move || readings.device_free()).await;
        let free = read.ok().flatten();
        if free.is_none() && !self.device_warned {
            self.device_warned = true;
            tracing::warn!(target: "gg_core::adaptive", "vram gate is enabled but device free memory was not readable (unsupported platform, busy, or not exactly one local device); no step up passes it until it is");
        }
        self.device = Some((handle, now, free));
        free
    }

    fn advance(
        &mut self,
        policy: &AdaptiveSelectionPolicy,
        inputs: &mut MemoryInputs,
        handle: ModelHandle,
        up: Option<UpStep<'_>>,
        now: Instant,
    ) {
        let low_bytes = policy.host_memory.as_ref().map(|host| host.low_bytes);
        let low = inputs.host_available.zip(low_bytes);
        self.low = low
            .filter(|(available, mark)| available < mark)
            .map(|_| next_low(self.low, handle, now));
        let room =
            up.filter(|(from, to, next)| room_check(policy, inputs, *from, *to, next).is_ok());
        self.room = room.map(|(_, target, _)| next_room(self.room, handle, target, now));
        (inputs.low, inputs.room) = (self.low, self.room);
        let low_for = |streak: LowStreak| now.saturating_duration_since(streak.since);
        self.report = MemoryReport {
            host_available_bytes: inputs.host_available,
            device_free_bytes: inputs.device_free,
            memory_low_ms: self
                .low
                .map(|streak| u64::try_from(low_for(streak).as_millis()).unwrap_or(u64::MAX)),
        };
    }

    /// Both streaks restart after any attempt. With a memory gate, a failed
    /// step up backs off its target and a completed memory step down backs
    /// off the tier it left, each for one window.
    pub(super) fn after_attempt(
        &mut self,
        policy: &AdaptiveSelectionPolicy,
        (from, to, trigger): (Option<usize>, usize, SwitchTrigger),
        outcome: &SwitchOutcome,
        now: Instant,
    ) {
        (self.low, self.room, self.device) = (None, None, None);
        let Some(from) = from.filter(|_| policy.memory_gated()) else {
            return;
        };
        let failed = matches!(
            outcome,
            SwitchOutcome::RolledBack { .. }
                | SwitchOutcome::RollbackFailed { .. }
                | SwitchOutcome::Unknown { .. }
        );
        let freed = trigger == SwitchTrigger::HostMemoryLow
            && matches!(outcome, SwitchOutcome::Switched { .. });
        if to > from && failed {
            self.backoff = Some((to, now));
        } else if freed {
            self.backoff = Some((from, now));
        }
    }
}

fn next_low(streak: Option<LowStreak>, handle: ModelHandle, now: Instant) -> LowStreak {
    match streak {
        Some(streak) if streak.handle == handle => LowStreak {
            samples: streak.samples.saturating_add(1),
            ..streak
        },
        _ => LowStreak {
            handle,
            since: now,
            samples: 1,
        },
    }
}

fn next_room(
    streak: Option<RoomStreak>,
    handle: ModelHandle,
    target: usize,
    now: Instant,
) -> RoomStreak {
    match streak {
        Some(streak) if streak.handle == handle && streak.target == target => RoomStreak {
            samples: streak.samples.saturating_add(1),
            ..streak
        },
        _ => RoomStreak {
            handle,
            target,
            since: now,
            samples: 1,
        },
    }
}

/// Take this evaluation's readings (only for gates that apply; the device
/// only at the measured layer count and when an idle step up could be
/// decided now), advance the streaks and return the controller's memory
/// inputs. An evaluation without a device reading has no room streak.
pub(super) async fn observe(
    ctx: &AdaptiveContext,
    (state, control): (&mut MemoryState, &AdaptiveState),
    (id, handle): (&str, ModelHandle),
    evidence: &[Option<&EvidenceRecord>],
    signals: &AdaptiveSignals,
) -> MemoryInputs {
    let (policy, now) = (&ctx.loaded.policy, signals.now);
    let mut inputs = MemoryInputs {
        gpu_layers: ctx.gpu_layers,
        ..MemoryInputs::default()
    };
    if !policy.enabled || !policy.gates_apply(ctx.gpu_layers) {
        state.reset();
        return inputs;
    }
    let from = policy.tiers.iter().position(|tier| tier.id == id);
    let up = from.and_then(|from| Some((from, from + 1, evidence.get(from + 1).copied()??)));
    inputs.backoff = state.backoff;
    if policy.host_memory.is_some() {
        inputs.host_available = ctx.readings.host_available();
    }
    let probe = AdaptiveSignals {
        memory: inputs,
        ..*signals
    };
    let open = up.is_some_and(|(from, _, _)| {
        device_read_wanted(policy, ctx.gpu_layers)
            && idle_step_up_open(policy, control, &probe, handle, from)
    });
    if open {
        inputs.device_free = state.device_free(ctx, handle, now).await;
    }
    state.advance(policy, &mut inputs, handle, up, now);
    inputs
}

#[cfg(test)]
#[path = "adaptive_executor_backoff_tests.rs"]
mod tests;
