// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! C Foreign Function Interface for GG-CORE
//!
//! Provides a stable C ABI for integration with non-Rust languages.
//! All functions use error codes and thread-local error messages.

mod auth;
mod build_identity;
mod error;
mod health;
mod inference;
mod inference_result;
mod inference_usage;
mod models;
mod runtime;
mod streaming;
mod typed;
mod typed_input;
mod typed_result;
mod types;

pub use auth::*;
pub use build_identity::core_get_build_identity_json;
pub use error::{core_clear_last_error, core_get_last_error, CoreErrorCode};
pub use health::*;
pub use inference::*;
pub use inference_usage::{core_infer_with_usage, CoreFinishReason, CoreInferenceUsage};
pub use models::*;
pub use runtime::*;
pub use streaming::*;
pub use typed::*;
pub use typed_input::MAX_MODEL_ID_BYTES;
pub use typed_result::*;
pub use types::*;
