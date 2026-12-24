//! KV cache element type for GGUF contexts (`GG_CORE_KV_TYPE`), split from
//! `working_memory.rs` (Section 4 Razor).
//!
//! `F16` is the default and the only qualified type. `Q8_0` stores K and V in
//! llama.cpp's `q8_0` blocks: 32 int8 values plus one f16 scale, 34 bytes per
//! 32 elements. llama.cpp requires flash attention for a quantized V cache
//! (`llama_init_from_model`: `Auto` is forced on, `Disabled` fails), and a
//! head length that the 32-element block divides. The estimate therefore
//! refuses (`None`) a `Q8_0` shape whose head lengths are not multiples of 32,
//! so admission never admits a context llama.cpp would reject or pad.

use std::fmt;

/// Element type of the K and V cache (variants spell the ggml type names).
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KvCacheKind {
    /// IEEE half precision, 2 bytes per element (default).
    #[default]
    F16,
    /// llama.cpp `q8_0`: 34 bytes per 32-element block.
    Q8_0,
}

/// Elements per `q8_0` block and bytes per block (`ggml` `block_q8_0`).
const Q8_0_BLOCK: u64 = 32;
const Q8_0_BLOCK_BYTES: u64 = 34;

impl KvCacheKind {
    /// Strict parse of `GG_CORE_KV_TYPE`: exactly `f16` or `q8_0`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "f16" => Some(Self::F16),
            "q8_0" => Some(Self::Q8_0),
            _ => None,
        }
    }

    /// The environment spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::F16 => "f16",
            Self::Q8_0 => "q8_0",
        }
    }

    /// Whether llama.cpp needs flash attention for this type (quantized V).
    pub const fn requires_flash_attention(self) -> bool {
        matches!(self, Self::Q8_0)
    }

    /// Bytes for `elements` cache elements stored in rows of `row` elements,
    /// rounded up, or `None` on overflow or a row the block cannot divide.
    pub fn cache_bytes(self, elements: u64, row: u64) -> Option<u64> {
        match self {
            Self::F16 => elements.checked_mul(2),
            Self::Q8_0 => {
                if row == 0 || !row.is_multiple_of(Q8_0_BLOCK) {
                    return None;
                }
                Some(elements.checked_mul(Q8_0_BLOCK_BYTES)?.div_ceil(Q8_0_BLOCK))
            }
        }
    }
}

impl fmt::Display for KvCacheKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(feature = "gguf")]
impl KvCacheKind {
    /// The llama-cpp-2 cache type passed as both `type_k` and `type_v`.
    pub fn as_llama(self) -> llama_cpp_2::context::params::KvCacheType {
        use llama_cpp_2::context::params::KvCacheType;
        match self {
            Self::F16 => KvCacheType::F16,
            Self::Q8_0 => KvCacheType::Q8_0,
        }
    }
}

#[cfg(test)]
#[path = "working_memory_kv_tests.rs"]
mod tests;
