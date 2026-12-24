//! Prefix-reuse scope for an authenticated IPC session
//! (`GG_CORE_PREFIX_CACHE`, `docs/integration/V1_INFERENCE_OPTIMIZATIONS.md`).
//!
//! The GGUF engine keeps a slot's KV only for requests that carry the same
//! opaque 32-byte [`ReuseScope`]. The daemon gives every authenticated
//! session its own scope:
//!
//! ```text
//! scope = SHA-256(DOMAIN || process_key || len(session_id) || session_id)
//! ```
//!
//! - `process_key` is 32 bytes from the OS CSPRNG, drawn once per process
//!   and held only in memory. It is never logged, persisted or sent.
//! - The session id is the CSPRNG id the handshake issued
//!   (`auth_session::generate_session_id`). The handshake token itself
//!   never enters the hash, and the scope never leaves the process.
//! - The hash is a keyed PRF: with the key secret, a scope reveals nothing
//!   about the session id, and the session id cannot be recovered from it.
//!   (No `hmac` crate is a direct dependency; with a fixed-length secret
//!   prefix and an output that is never disclosed, length extension gives
//!   an attacker nothing.)
//!
//! Isolation: different sessions get different scopes (a collision needs a
//! SHA-256 collision), so their requests never share KV. A session lives
//! on one connection (the handshake binds it there), so a reconnect is a
//! new session with a new scope: there is no cross-connection reuse. A
//! restart draws a new key, so no scope survives the process. An
//! operator-defined tenant scope (shared across a tenant's sessions) would
//! be a separate, explicit addition. Embedded Rust/FFI/Python callers pass
//! no scope and never reuse.

use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use super::auth::SessionToken;
use crate::engine::ReuseScope;

/// Domain separation: this hash is used for nothing else.
const DOMAIN: &[u8] = b"gg-core/v1/prefix-reuse-scope\0";

static PROCESS_KEY: OnceLock<[u8; 32]> = OnceLock::new();

/// The per-process secret key, drawn from the OS CSPRNG on first use.
fn process_key() -> &'static [u8; 32] {
    PROCESS_KEY.get_or_init(|| {
        use rand::{RngCore, TryRngCore};
        let mut key = [0u8; 32];
        rand::rngs::OsRng
            .unwrap_err()
            .fill_bytes(key.as_mut_slice());
        key
    })
}

/// The reuse scope of one authenticated session (stable for its lifetime
/// within this process).
pub(crate) fn session_scope(session: &SessionToken) -> ReuseScope {
    derive(process_key(), session.as_str())
}

/// The reuse scope of an optional session: `None` (no authenticated
/// session, for example `require_auth` off) never reuses.
pub(crate) fn optional_scope(session: Option<&SessionToken>) -> Option<ReuseScope> {
    session.map(session_scope)
}

/// Keyed hash of `session_id` under `key`. The length prefix keeps the
/// encoding injective.
fn derive(key: &[u8; 32], session_id: &str) -> ReuseScope {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(key);
    hasher.update((session_id.len() as u64).to_le_bytes());
    hasher.update(session_id.as_bytes());
    hasher.finalize().into()
}

#[cfg(test)]
#[path = "reuse_scope_tests.rs"]
mod tests;
