//! Physical (symlink-aware) containment for validated model paths.
//!
//! `ModelLoader::validate_path` normalizes lexically so traversal can never
//! escape the allowlist on paper. Lexical checks cannot see filesystem
//! indirection: a symlink planted inside `models/` resolves wherever it
//! points. This module resolves the *real* location of an existing
//! candidate and requires it to lie under the real location of an allowed
//! root. Absent paths pass (nothing can be read through them; the loader
//! reports NotFound), dangling or unresolvable entries fail closed.

use std::fs::Metadata;
use std::path::{Path, PathBuf};

use crate::telemetry::{log_security_event, SecurityEvent};

/// Result of resolving a candidate against the allowed roots.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Physical {
    /// The candidate exists and its real path is under an allowed root.
    Contained,
    /// Nothing exists at the candidate path (lexical result stands).
    Absent,
    /// The candidate resolves outside every allowed root, or cannot be
    /// resolved (dangling symlink, unreadable component).
    Escapes,
}

/// Resolve `candidate` physically and classify it against `roots`.
pub(super) fn check(candidate: &Path, roots: &[PathBuf]) -> Physical {
    match std::fs::symlink_metadata(candidate) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Physical::Absent,
        Err(_) => return Physical::Escapes,
        Ok(_) => {}
    }
    let real = match candidate.canonicalize() {
        Ok(p) => p,
        Err(_) => return Physical::Escapes,
    };
    let contained = roots
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .any(|root| real.starts_with(&root));
    if contained {
        Physical::Contained
    } else {
        log_security_event(
            SecurityEvent::PathTraversalAttempt,
            "model path resolves outside the allowed directories (filesystem indirection)",
            &[
                ("requested", &candidate.display().to_string()),
                ("resolved", &real.display().to_string()),
            ],
        );
        Physical::Escapes
    }
}

/// True when a directory strictly between `root` and the final component of
/// `candidate` is a symbolic link or, on Windows, any reparse point
/// (junction, mount point, cloud placeholder). The root itself may be a link
/// (deployments point `models/` at another volume) and the final component is
/// refused by the no-follow custody open. A missing component ends the walk:
/// nothing beneath it can be read. Unreadable components fail closed.
pub(super) fn has_intermediate_link(candidate: &Path, root: &Path) -> bool {
    let Ok(below) = candidate.strip_prefix(root) else {
        return true;
    };
    let mut parts: Vec<_> = below.components().collect();
    parts.pop();
    let mut current = root.to_path_buf();
    for part in parts {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if is_link(&meta) => return refuse_link(candidate),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        }
    }
    false
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn refuse_link(candidate: &Path) -> bool {
    log_security_event(
        SecurityEvent::PathTraversalAttempt,
        "model path traverses a directory link or reparse point below its allowed root",
        &[("requested", &candidate.display().to_string())],
    );
    true
}
