//! Wire format and schema validation for IPC messages.
//!
//! Split into sub-modules for Section 4 compliance:
//! - `protocol_types`: Message types, enums, structs
//! - `protocol_codec`: Encode/decode functions

pub use super::protocol_capability_types::*;
pub use super::protocol_codec::*;
pub use super::protocol_model_types::*;
pub use super::protocol_release_types::*;
pub use super::protocol_selection_types::*;
pub use super::protocol_structured::*;
pub use super::protocol_switch_types::*;
pub use super::protocol_types::*;
pub use super::protocol_usage_types::*;

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
