//! Session reuse scopes: deterministic per session within a process,
//! distinct across sessions, keyed (never a bare hash of an identity).

use std::time::Duration;

use sha2::{Digest, Sha256};

use super::*;
use crate::ipc::auth::SessionAuth;

fn token(id: &str) -> SessionToken {
    SessionToken(id.to_string())
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[test]
fn scope_is_deterministic_within_the_process() {
    let session = token(&"ab".repeat(32));
    let first = session_scope(&session);
    assert_eq!(first, session_scope(&session));
    assert_eq!(first, session_scope(&session.clone()));
    assert_eq!(optional_scope(Some(&session)), Some(first));
}

#[test]
fn different_sessions_get_different_scopes() {
    let a = session_scope(&token(&"ab".repeat(32)));
    let b = session_scope(&token(&"cd".repeat(32)));
    assert_ne!(a, b);
    // A one-character difference still changes the scope.
    let c = session_scope(&token(&format!("{}ac", "ab".repeat(31))));
    assert_ne!(a, c);
}

#[test]
fn no_session_means_no_scope() {
    assert_eq!(optional_scope(None), None);
}

#[test]
fn scope_is_keyed_not_a_bare_hash_of_the_session_id() {
    let id = "ab".repeat(32);
    let scope = session_scope(&token(&id));
    // Not recoverable from public inputs alone: neither an unkeyed hash of
    // the id nor the same derivation under a known (zero) key.
    assert_ne!(scope, sha256(id.as_bytes()));
    assert_ne!(scope, derive(&[0u8; 32], &id));
    // The key is an input: a different key gives a different scope.
    assert_ne!(derive(&[1u8; 32], &id), derive(&[2u8; 32], &id));
    // The process key is drawn once and is not trivially zero.
    assert_eq!(process_key(), process_key());
    assert_ne!(process_key(), &[0u8; 32]);
}

#[test]
fn the_scope_does_not_embed_session_id_bytes() {
    let id = "ab".repeat(32);
    let scope = session_scope(&token(&id));
    let id_bytes = id.as_bytes();
    let embedded = scope
        .windows(4)
        .any(|w| id_bytes.windows(4).any(|i| i == w));
    assert!(!embedded, "scope must not carry session id bytes");
}

#[test]
fn the_length_prefix_keeps_the_encoding_injective() {
    let key = [7u8; 32];
    assert_ne!(derive(&key, "ab"), derive(&key, "abc"));
    assert_ne!(derive(&key, ""), derive(&key, "\0"));
}

/// Two handshakes with the same token are two sessions with two scopes; the
/// handshake token never enters the derivation.
#[tokio::test]
async fn each_handshake_is_its_own_scope_and_the_token_is_not_an_input() {
    let secret = "handshake-token-under-test";
    let auth = SessionAuth::new(secret, Duration::from_secs(60));
    let first = auth.authenticate(secret).await.expect("first session");
    let second = auth.authenticate(secret).await.expect("second session");
    let (a, b) = (session_scope(&first), session_scope(&second));
    assert_ne!(a, b, "a reconnect (new handshake) gets a new scope");
    assert_ne!(a, sha256(secret.as_bytes()));
    assert_ne!(a, derive(process_key(), secret));
    assert_eq!(a, session_scope(&first), "stable for the session");
}
