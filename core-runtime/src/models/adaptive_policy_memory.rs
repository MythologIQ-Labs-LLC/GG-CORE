//! Optional memory gates of the adaptive policy (#137, sidecar of
//! `adaptive_policy.rs`, Section 4 Razor). A policy file without
//! `host_memory`, `vram` and per-tier `vram_bytes` parses and behaves exactly
//! as before: no reading is taken and no memory rule applies. A daemon that
//! predates these fields refuses a file that carries them (unknown fields).
//!
//! The gates are advisory readings taken before a switch, not enforcement:
//! nothing here stops a load from paging the host.

use std::time::Duration;

use serde::Deserialize;

use super::AdaptiveSelectionPolicy;

/// Shortest hold the operator may configure for a memory condition.
const MIN_HOLD_MS: u64 = 5_000;

/// Host RAM gate. A step up needs `resident + working + margin_bytes` of
/// available physical memory, sustained for `room_hold_ms`; availability
/// below `low_bytes` for `low_hold_ms` steps one tier down.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostMemoryPolicy {
    pub margin_bytes: u64,
    pub low_bytes: u64,
    pub low_hold_ms: u64,
    pub room_hold_ms: u64,
}

/// Device memory gate. Every tier's `vram_bytes` is the operator's measured
/// per-process VRAM at `measured_gpu_layers`; any other resolved layer count
/// reads unknown and holds every step up.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VramPolicy {
    pub margin_bytes: u64,
    pub measured_gpu_layers: u32,
    pub room_hold_ms: u64,
}

impl AdaptiveSelectionPolicy {
    /// Either memory gate is configured (the only case that takes readings,
    /// tracks streaks or applies a memory backoff).
    pub(crate) fn memory_gated(&self) -> bool {
        self.host_memory.is_some() || self.vram.is_some()
    }

    /// The device gate applies on a daemon that resolved `gpu_layers`: `vram`
    /// is configured and the daemon offloads. An unresolved count still
    /// applies (and reads unknown); zero layers turns the gate off.
    pub(crate) fn vram_applies(&self, gpu_layers: Option<u32>) -> bool {
        self.vram.is_some() && gpu_layers != Some(0)
    }

    /// A memory gate applies on this daemon. Without one a step up takes no
    /// reading, no settle time and no backoff, exactly as a legacy policy.
    pub(crate) fn gates_apply(&self, gpu_layers: Option<u32>) -> bool {
        self.host_memory.is_some() || self.vram_applies(gpu_layers)
    }

    /// How long the step-up gates that apply must have passed: the longer
    /// `room_hold_ms` of those gates.
    pub(crate) fn room_hold(&self, gpu_layers: Option<u32>) -> Duration {
        let host = self.host_memory.as_ref().map(|h| h.room_hold_ms);
        let vram = self.vram.as_ref().filter(|_| self.vram_applies(gpu_layers));
        let vram = vram.map(|v| v.room_hold_ms);
        Duration::from_millis(host.max(vram).unwrap_or(0))
    }

    pub(super) fn validate_memory(&self) -> Result<(), &'static str> {
        if let Some(host) = &self.host_memory {
            self.validate_host(host)?;
        }
        match &self.vram {
            Some(vram) => self.validate_vram(vram),
            None if self.tiers.iter().any(|tier| tier.vram_bytes.is_some()) => {
                Err("tier vram_bytes needs a vram block")
            }
            None => Ok(()),
        }
    }

    fn validate_host(&self, host: &HostMemoryPolicy) -> Result<(), &'static str> {
        if host.margin_bytes == 0 || host.low_bytes == 0 {
            return Err("host_memory byte thresholds must be nonzero");
        }
        if host.low_bytes >= host.margin_bytes {
            return Err("host_memory low_bytes must be below margin_bytes");
        }
        self.validate_hold(host.low_hold_ms)?;
        self.validate_hold(host.room_hold_ms)?;
        if self.max_switches_per_window < 2 {
            return Err("host_memory needs max_switches_per_window of at least 2");
        }
        self.validate_room_hold(host.room_hold_ms)
    }

    fn validate_vram(&self, vram: &VramPolicy) -> Result<(), &'static str> {
        if vram.margin_bytes == 0 || vram.measured_gpu_layers == 0 {
            return Err("vram margin_bytes and measured_gpu_layers must be nonzero");
        }
        self.validate_hold(vram.room_hold_ms)?;
        self.validate_room_hold(vram.room_hold_ms)?;
        let measured = |bytes: Option<u64>| bytes.is_some_and(|b| b > 0);
        if !self.tiers.iter().all(|tier| measured(tier.vram_bytes)) {
            return Err("vram needs a nonzero vram_bytes on every tier");
        }
        Ok(())
    }

    fn validate_hold(&self, hold_ms: u64) -> Result<(), &'static str> {
        if hold_ms < MIN_HOLD_MS || hold_ms < self.evaluate_every_ms {
            return Err("memory hold times must be at least 5000 ms and evaluate_every_ms");
        }
        Ok(())
    }

    fn validate_room_hold(&self, room_hold_ms: u64) -> Result<(), &'static str> {
        if self.window_ms < room_hold_ms {
            return Err("window_ms must be at least room_hold_ms");
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "adaptive_policy_memory_tests.rs"]
mod tests;
