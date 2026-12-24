//! Local CPU observation for offline evidence collection (#50).
//!
//! This is deliberately not a full environment fingerprint. It records
//! process-visible facts, which can be affected by virtualization and CPU
//! affinity. GPU, driver, OS build and loaded native-library identity are
//! separate evidence requirements. No IPC or eligibility changes.

use serde::Serialize;
use sha2::{Digest, Sha256};

/// Versioned local observation. No host name, serial, MAC or user identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct HardwareObservation {
    pub schema_version: u16,
    pub target_os: &'static str,
    pub target_arch: &'static str,
    pub pointer_bits: u32,
    pub available_parallelism: Option<usize>,
    /// x86-64 CPUID identity, or None on other architectures.
    pub x86_identity: Option<X86Identity>,
    /// Selected process-usable ISA features, in lexical order.
    /// None indicates that this architecture is not probed here.
    pub usable_isa: Option<Vec<&'static str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct X86Identity {
    pub vendor: String,
    /// Raw CPUID leaf 1 EAX processor signature (family/model/stepping).
    /// This is not a processor serial number.
    pub signature: u32,
    pub hypervisor_present: bool,
}

impl HardwareObservation {
    pub fn detect() -> Self {
        Self {
            schema_version: 1,
            target_os: std::env::consts::OS,
            target_arch: std::env::consts::ARCH,
            pointer_bits: usize::BITS,
            available_parallelism: std::thread::available_parallelism().ok().map(|n| n.get()),
            x86_identity: x86_identity(),
            usable_isa: usable_isa(),
        }
    }

    /// Digest of this exact versioned observation's compact JSON encoding.
    /// NOT an EvidenceKey environment_sha256: this observation omits drivers,
    /// native dependency identity, OS version, GPUs and daemon configuration.
    pub fn observation_sha256(&self) -> Result<String, serde_json::Error> {
        let bytes = serde_json::to_vec(self)?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

#[cfg(all(target_arch = "x86_64", not(target_env = "sgx")))]
fn x86_identity() -> Option<X86Identity> {
    use std::arch::x86_64::__cpuid;

    let base = __cpuid(0);
    if base.eax < 1 {
        return None;
    }
    let mut vendor = Vec::with_capacity(12);
    vendor.extend_from_slice(&base.ebx.to_le_bytes());
    vendor.extend_from_slice(&base.edx.to_le_bytes());
    vendor.extend_from_slice(&base.ecx.to_le_bytes());
    let vendor = String::from_utf8(vendor).ok()?;
    if !vendor
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b' ')
    {
        return None;
    }
    let leaf = __cpuid(1);
    Some(X86Identity {
        vendor,
        signature: leaf.eax,
        hypervisor_present: leaf.ecx & (1 << 31) != 0,
    })
}

#[cfg(not(all(target_arch = "x86_64", not(target_env = "sgx"))))]
fn x86_identity() -> Option<X86Identity> {
    None
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn usable_isa() -> Option<Vec<&'static str>> {
    let mut features = Vec::new();
    macro_rules! detect {
        ($($feature:tt),+ $(,)?) => {
            $(if std::arch::is_x86_feature_detected!($feature) {
                features.push($feature);
            })+
        };
    }
    detect!("avx", "avx2", "avx512f", "bmi2", "f16c", "fma", "sse4.1", "sse4.2");
    features.sort_unstable();
    Some(features)
}

#[cfg(target_arch = "aarch64")]
fn usable_isa() -> Option<Vec<&'static str>> {
    let mut features = Vec::new();
    macro_rules! detect {
        ($($feature:tt),+ $(,)?) => {
            $(if std::arch::is_aarch64_feature_detected!($feature) {
                features.push($feature);
            })+
        };
    }
    detect!("dotprod", "fp16", "neon");
    features.sort_unstable();
    Some(features)
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
fn usable_isa() -> Option<Vec<&'static str>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_is_bounded_and_digest_matches_serialization() {
        let observation = HardwareObservation::detect();
        assert_eq!(observation.target_arch, std::env::consts::ARCH);
        assert_eq!(observation.pointer_bits, usize::BITS);
        assert_ne!(observation.available_parallelism, Some(0));
        if let Some(features) = &observation.usable_isa {
            assert!(features.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let bytes = serde_json::to_vec(&observation).unwrap();
        assert_eq!(
            observation.observation_sha256().unwrap(),
            hex::encode(Sha256::digest(bytes))
        );
    }
}
