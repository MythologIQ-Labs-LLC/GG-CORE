//! GPU-only GGUF environment settings (sidecar of `config_gguf.rs`):
//! `GG_CORE_MOE_EXPERTS=gpu|cpu|cpu:N`.
//!
//! Strict like every resource setting (#194): absent is `gpu` (llama.cpp's
//! unchanged placement); an invalid value, or `cpu`/`cpu:N` without a gguf-cuda
//! build and GPU layer offload, fails the load instead of being ignored.

use std::ffi::OsStr;

use super::resource::ResourceConfigError;
use super::ConfigError;
use crate::engine::gguf::MoeExpertPlacement;

pub(crate) const MOE_VAR: &str = "GG_CORE_MOE_EXPERTS";

/// Pure strict parse of `GG_CORE_MOE_EXPERTS`.
pub(crate) fn parse_moe_experts(
    raw: Option<&OsStr>,
    n_gpu_layers: u32,
    cuda_compiled: bool,
) -> Result<MoeExpertPlacement, ResourceConfigError> {
    let Some(raw) = raw else {
        return Ok(MoeExpertPlacement::Gpu);
    };
    let placement =
        raw.to_str()
            .and_then(MoeExpertPlacement::parse)
            .ok_or(ResourceConfigError::Invalid {
                var: MOE_VAR,
                expected: "gpu, cpu or cpu:N with N in 1..=512",
            })?;
    placement
        .validate(n_gpu_layers, cuda_compiled)
        .map_err(|_| ResourceConfigError::OutOfRange {
            var: MOE_VAR,
            expected: "gpu unless gguf-cuda is compiled and GG_CORE_N_GPU_LAYERS > 0",
        })?;
    Ok(placement)
}

/// Read the process variable for an already-validated layer count.
pub(crate) fn load_moe_experts(n_gpu_layers: u32) -> Result<MoeExpertPlacement, ConfigError> {
    Ok(parse_moe_experts(
        std::env::var_os(MOE_VAR).as_deref(),
        n_gpu_layers,
        cfg!(feature = "gguf-cuda"),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(
        raw: &str,
        layers: u32,
        cuda: bool,
    ) -> Result<MoeExpertPlacement, ResourceConfigError> {
        parse_moe_experts(Some(OsStr::new(raw)), layers, cuda)
    }

    #[test]
    fn absent_is_the_unchanged_gpu_placement() {
        for (layers, cuda) in [(0, false), (8, true)] {
            assert_eq!(
                parse_moe_experts(None, layers, cuda),
                Ok(MoeExpertPlacement::Gpu)
            );
        }
    }

    #[test]
    fn only_exact_spellings_parse() {
        assert_eq!(parse("gpu", 0, false), Ok(MoeExpertPlacement::Gpu));
        assert_eq!(parse("cpu", 8, true), Ok(MoeExpertPlacement::Cpu));
        assert_eq!(
            parse("cpu:27", 8, true),
            Ok(MoeExpertPlacement::CpuBlocks(27))
        );
        for bad in [
            "", "GPU", "Cpu", "host", "auto", " cpu", "1", "cpu:0", "cpu:01", "cpu:513",
        ] {
            assert!(
                matches!(
                    parse(bad, 8, true),
                    Err(ResourceConfigError::Invalid { var: MOE_VAR, .. })
                ),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn cpu_requires_cuda_build_and_layer_offload() {
        for (layers, cuda) in [(0, true), (8, false), (0, false)] {
            for raw in ["cpu", "cpu:3"] {
                assert!(
                    matches!(
                        parse(raw, layers, cuda),
                        Err(ResourceConfigError::OutOfRange { var: MOE_VAR, .. })
                    ),
                    "{raw}, layers {layers}, cuda {cuda}"
                );
            }
        }
    }

    #[test]
    fn loader_reads_and_refuses_the_process_variable() {
        let _lock = crate::test_env::env_guard();
        std::env::set_var(MOE_VAR, "gpu");
        assert_eq!(load_moe_experts(0).unwrap(), MoeExpertPlacement::Gpu);
        std::env::set_var(MOE_VAR, "sideways");
        assert!(matches!(load_moe_experts(4), Err(ConfigError::Resource(_))));
        std::env::set_var(MOE_VAR, "cpu");
        assert_eq!(
            load_moe_experts(4).is_ok(),
            cfg!(feature = "gguf-cuda"),
            "cpu is accepted only by a gguf-cuda build with offload"
        );
        assert!(load_moe_experts(0).is_err());
        std::env::remove_var(MOE_VAR);
        assert_eq!(load_moe_experts(0).unwrap(), MoeExpertPlacement::Gpu);
    }
}
