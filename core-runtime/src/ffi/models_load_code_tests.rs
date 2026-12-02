//! FFI load error-code ABI (plan v3 H), split from `models.rs` (Razor).
use super::*;
use crate::models::{LifecycleError, LoadError, ModelOpError};

/// Plan v3 H: the admitted load path keeps the pre-pool ABI codes.
#[test]
fn admitted_load_errors_keep_their_abi_codes() {
    let code = |e| load_error_code(e);
    let path = |e| code(ModelOpError::Path(e));
    assert_eq!(
        path(LoadError::PathNotAllowed("x".into())),
        CoreErrorCode::InvalidParams
    );
    assert_eq!(
        path(LoadError::NotFound("x".into())),
        CoreErrorCode::ModelNotFound
    );
    assert_eq!(
        path(LoadError::InvalidFormat("x".into())),
        CoreErrorCode::ModelLoadFailed
    );
    assert_eq!(
        code(ModelOpError::Backend("x".into())),
        CoreErrorCode::ModelLoadFailed
    );
    assert_eq!(code(ModelOpError::Busy), CoreErrorCode::ModelLoadFailed);
    let full = LifecycleError::ResourceExhausted("pool".into());
    assert_eq!(
        code(ModelOpError::Lifecycle(full)),
        CoreErrorCode::ModelLoadFailed
    );
}
