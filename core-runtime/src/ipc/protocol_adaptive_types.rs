//! Read-only adaptive tier selection status over IPC (#50 gap 6).
//!
//! `{"type":"adaptive_status_request"}` (authenticated) answers
//! `adaptive_status_response` with this body. Advertised by
//! [`ADAPTIVE_STATUS_FEATURE`] in `handshake_ack.features`; a client must
//! check it first (an older daemon answers `error{code:400}`). The frame
//! reads state only: it cannot enable, disable, steer or trigger a switch.

use serde::{Deserialize, Serialize};

use crate::models::adaptive_runtime::status::{
    AdaptiveStatusSnapshot, LastSwitch, LastSwitchCause, SwitchTrigger,
};

/// Protocol feature advertised in `handshake_ack.features`.
pub const ADAPTIVE_STATUS_FEATURE: &str = "adaptive_status_v1";

/// The most recent adaptive switch attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveLastSwitch {
    pub to_tier: String,
    /// The switch phase vocabulary: `loaded_unverified`, `refused`,
    /// `release_pending`, `rolled_back_unverified`, `rollback_failed`,
    /// `unknown`.
    pub outcome: String,
    pub at_unix_ms: u64,
}

/// `adaptive_status_response` body. Optional fields are omitted when
/// unknown; future fields are additive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AdaptiveStatusResponse {
    /// The adaptive evaluation loop is running.
    pub enabled: bool,
    /// Policy tier IDs, lowest first (empty without a policy).
    #[serde(default)]
    pub tiers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tier: Option<String>,
    /// A hold reason (`steady`, `dwell`, `cooldown`, `host_memory`,
    /// `memory_settling`, ...) or `switch_attempted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_switch: Option<AdaptiveLastSwitch>,
    #[serde(default)]
    pub cooldown_remaining_ms: u64,
    /// Closed diagnostic code for the target failure of a
    /// `rolled_back_unverified` or `rollback_failed` last switch (#137);
    /// omitted otherwise and by daemons that predate it. Never an error
    /// text, path, digest or identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_switch_cause: Option<AdaptiveSwitchCause>,
    /// Host physical memory available at the last evaluation (#137); only
    /// with the policy's `host_memory` gate and a known reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_available_bytes: Option<u64>,
    /// Offload device free memory less its reserve at the last evaluation;
    /// only when the policy's `vram` gate read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_free_bytes: Option<u64>,
    /// How long host availability has stayed below the policy's low mark;
    /// omitted when it is not below it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_low_ms: Option<u64>,
    /// What triggered `last_switch`; omitted without one and by daemons
    /// that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_switch_trigger: Option<AdaptiveSwitchTrigger>,
}

/// `last_switch_trigger` vocabulary. An unrecognised future code reads as
/// `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AdaptiveSwitchTrigger {
    /// The matching queue was idle: a step up.
    QueueIdle,
    /// Queue depth or age reached the pressure threshold: a step down.
    QueuePressure,
    /// Host memory stayed below the low mark: a step down.
    HostMemoryLow,
    #[serde(other)]
    Unknown,
}

impl From<SwitchTrigger> for AdaptiveSwitchTrigger {
    fn from(trigger: SwitchTrigger) -> Self {
        match trigger {
            SwitchTrigger::QueueIdle => Self::QueueIdle,
            SwitchTrigger::QueuePressure => Self::QueuePressure,
            SwitchTrigger::HostMemoryLow => Self::HostMemoryLow,
        }
    }
}

impl AdaptiveSwitchTrigger {
    /// The wire code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::QueueIdle => "queue_idle",
            Self::QueuePressure => "queue_pressure",
            Self::HostMemoryLow => "host_memory_low",
            Self::Unknown => "unknown",
        }
    }
}

/// `last_switch_cause` vocabulary. An unrecognised future code reads as
/// `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AdaptiveSwitchCause {
    /// The target's bytes failed the daemon's actual digest comparison.
    TargetHashMismatch,
    /// Any other or unattributed target failure.
    #[serde(other)]
    Unknown,
}

impl From<LastSwitchCause> for AdaptiveSwitchCause {
    fn from(cause: LastSwitchCause) -> Self {
        match cause {
            LastSwitchCause::TargetHashMismatch => Self::TargetHashMismatch,
            LastSwitchCause::Unknown => Self::Unknown,
        }
    }
}

impl AdaptiveSwitchCause {
    /// The wire code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TargetHashMismatch => "target_hash_mismatch",
            Self::Unknown => "unknown",
        }
    }
}

impl From<LastSwitch> for AdaptiveLastSwitch {
    fn from(last: LastSwitch) -> Self {
        Self {
            to_tier: last.to_tier,
            outcome: last.outcome,
            at_unix_ms: last.at_unix_ms,
        }
    }
}

impl From<AdaptiveStatusSnapshot> for AdaptiveStatusResponse {
    fn from(s: AdaptiveStatusSnapshot) -> Self {
        Self {
            enabled: s.enabled,
            tiers: s.tiers,
            current_tier: s.current_tier,
            last_decision: s.last_decision,
            last_switch_trigger: s.last_switch.as_ref().map(|last| last.trigger.into()),
            last_switch: s.last_switch.map(AdaptiveLastSwitch::from),
            cooldown_remaining_ms: s.cooldown_remaining_ms,
            last_switch_cause: None,
            host_available_bytes: s.host_available_bytes,
            device_free_bytes: s.device_free_bytes,
            memory_low_ms: s.memory_low_ms,
        }
    }
}
