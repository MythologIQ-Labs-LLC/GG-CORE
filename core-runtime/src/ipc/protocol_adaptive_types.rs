//! Read-only adaptive tier selection status over IPC (#50 gap 6).
//!
//! `{"type":"adaptive_status_request"}` (authenticated) answers
//! `adaptive_status_response` with this body. Advertised by
//! [`ADAPTIVE_STATUS_FEATURE`] in `handshake_ack.features`; a client must
//! check it first (an older daemon answers `error{code:400}`). The frame
//! reads state only: it cannot enable, disable, steer or trigger a switch.

use serde::{Deserialize, Serialize};

use crate::models::adaptive_runtime::status::{AdaptiveStatusSnapshot, LastSwitch};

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
    /// A hold reason (`steady`, `dwell`, `cooldown`, ...) or
    /// `switch_attempted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_switch: Option<AdaptiveLastSwitch>,
    #[serde(default)]
    pub cooldown_remaining_ms: u64,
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
            last_switch: s.last_switch.map(AdaptiveLastSwitch::from),
            cooldown_remaining_ms: s.cooldown_remaining_ms,
        }
    }
}
