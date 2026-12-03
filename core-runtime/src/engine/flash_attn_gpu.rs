// Copyright 2024-2026 GG-CORE Contributors
// Licensed under the Apache License, Version 2.0

//! Flash Attention GPU sizing types.
//!
//! GG-CORE ships no GPU attention kernel of its own. GPU flash attention is
//! llama.cpp's `GGML_OP_FLASH_ATTN_EXT` kernel (CUDA and Metal backends),
//! selected per GGUF load by `GgufConfig::flash_attn`
//! (`engine::gguf::FlashAttentionPolicy`). The former `CudaFlashAttn` and
//! `MetalFlashAttn` stubs never executed a kernel (their forward paths
//! returned "not implemented") and had no serving caller; they are retired.
//! What remains is the tiling/memory arithmetic and the error type.

use thiserror::Error;

/// Flash Attention GPU Error
#[derive(Debug, Error)]
pub enum FlashAttnGpuError {
    #[error("Flash Attention requires compute capability 8.0+")]
    InsufficientComputeCapability,

    #[error("GPU memory allocation failed: {0}")]
    AllocationFailed(String),

    #[error("Kernel launch failed: {0}")]
    KernelLaunchFailed(String),

    #[error("Flash Attention not supported on this device")]
    NotSupported,

    #[error("Invalid attention parameters: {0}")]
    InvalidParams(String),
}

/// Flash Attention Configuration for GPU
#[derive(Debug, Clone)]
pub struct FlashAttnGpuConfig {
    /// Sequence length
    pub seq_len: usize,
    /// Number of attention heads
    pub num_heads: usize,
    /// Head dimension
    pub head_dim: usize,
    /// Number of key-value heads (for GQA/MQA)
    pub num_kv_heads: usize,
    /// Block size for tiling
    pub block_size: usize,
    /// Whether to use causal attention
    pub causal: bool,
    /// Softmax scale (typically 1/sqrt(head_dim))
    pub scale: f32,
    /// Dropout probability (0.0 for inference)
    pub dropout: f32,
}

impl Default for FlashAttnGpuConfig {
    fn default() -> Self {
        Self {
            seq_len: 2048,
            num_heads: 32,
            head_dim: 128,
            num_kv_heads: 32,
            block_size: 128,
            causal: true,
            scale: 0.0884, // 1/sqrt(128)
            dropout: 0.0,
        }
    }
}

impl FlashAttnGpuConfig {
    /// Create a new configuration
    pub fn new(seq_len: usize, num_heads: usize, head_dim: usize) -> Self {
        let scale = 1.0 / (head_dim as f32).sqrt();
        Self {
            seq_len,
            num_heads,
            head_dim,
            num_kv_heads: num_heads,
            block_size: 128,
            causal: true,
            scale,
            dropout: 0.0,
        }
    }

    /// Set number of KV heads for grouped-query attention
    pub fn with_kv_heads(mut self, num_kv_heads: usize) -> Self {
        self.num_kv_heads = num_kv_heads;
        self
    }

    /// Set causal attention
    pub fn with_causal(mut self, causal: bool) -> Self {
        self.causal = causal;
        self
    }

    /// Calculate memory required for attention (in bytes)
    pub fn memory_required(&self, batch_size: usize) -> usize {
        // Q, K, V tensors
        let qkv_size = batch_size
            * self.seq_len
            * (self.num_heads + 2 * self.num_kv_heads)
            * self.head_dim
            * 2; // f16

        // Output tensor
        let output_size = batch_size * self.seq_len * self.num_heads * self.head_dim * 2;

        // Softmax LSE (log-sum-exp) - per head per sequence position
        let lse_size = batch_size * self.num_heads * self.seq_len * 4; // f32

        qkv_size + output_size + lse_size
    }

    /// Get number of blocks for sequence
    pub fn num_blocks(&self) -> usize {
        self.seq_len.div_ceil(self.block_size)
    }
}

/// Flash Attention GPU kernel interface. There is no in-tree implementor:
/// serving uses llama.cpp's kernel through `GgufConfig::flash_attn`.
pub trait FlashAttnGpuKernel {
    /// Run forward pass
    fn forward(
        &self,
        query: &[f16],
        key: &[f16],
        value: &[f16],
        batch_size: usize,
    ) -> Result<Vec<f16>, FlashAttnGpuError>;

    /// Get the configuration
    fn config(&self) -> &FlashAttnGpuConfig;
}

/// f16 type alias (would use half crate in production)
#[allow(non_camel_case_types)]
pub type f16 = half::f16;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_flash_attn_config_default() {
        let config = FlashAttnGpuConfig::default();
        assert_eq!(config.seq_len, 2048);
        assert_eq!(config.num_heads, 32);
        assert_eq!(config.head_dim, 128);
        assert!(config.causal);
    }

    #[test]
    fn test_flash_attn_config_new() {
        let config = FlashAttnGpuConfig::new(4096, 48, 64);
        assert_eq!(config.seq_len, 4096);
        assert_eq!(config.num_heads, 48);
        assert_eq!(config.head_dim, 64);
        assert!((config.scale - 0.125).abs() < 0.01); // 1/sqrt(64)
    }

    #[test]
    fn test_flash_attn_memory_required() {
        let config = FlashAttnGpuConfig::new(2048, 32, 128);
        let memory = config.memory_required(1);

        // Q: 2048 * 32 * 128 * 2 = 16MB
        // K: 2048 * 32 * 128 * 2 = 16MB
        // V: 2048 * 32 * 128 * 2 = 16MB
        // O: 2048 * 32 * 128 * 2 = 16MB
        // LSE: 1 * 32 * 2048 * 4 = 256KB
        // Total: ~64MB + overhead
        assert!(memory > 60_000_000);
        assert!(memory < 80_000_000);
    }

    #[test]
    fn test_flash_attn_num_blocks() {
        let config = FlashAttnGpuConfig::new(2048, 32, 128);
        assert_eq!(config.num_blocks(), 16); // 2048 / 128

        let config = FlashAttnGpuConfig::new(4096, 32, 128);
        assert_eq!(config.num_blocks(), 32); // 4096 / 128
    }

    #[test]
    fn test_flash_attn_with_kv_heads() {
        let config = FlashAttnGpuConfig::new(2048, 32, 128).with_kv_heads(8); // GQA with 8 KV heads

        assert_eq!(config.num_heads, 32);
        assert_eq!(config.num_kv_heads, 8);
    }
}
