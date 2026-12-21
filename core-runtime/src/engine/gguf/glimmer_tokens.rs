//! Muse Glimmer 1.5 prompt-token compatibility (#335).
//!
//! Meta's official serving template (sha256 ea996e9c…, muse-inference
//! 2324b706) writes `bos_token` itself, while GG-CORE tokenizes with
//! `add_special`. A prompt rendered by that template would otherwise reach
//! inference as `[BOS, BOS, …]`. For `muse-glimmer` only, a duplicated
//! leading BOS is collapsed to one; other architectures are unchanged.
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::token::LlamaToken;

const ARCH: &str = "muse-glimmer";

/// The GGUF `general.architecture`, or empty when absent.
pub(super) fn arch(model: &LlamaModel) -> String {
    model
        .meta_val_str("general.architecture")
        .unwrap_or_default()
}

/// Remove one BOS when the prompt starts with two, for Muse Glimmer only.
pub(super) fn collapse_leading_bos(arch: &str, bos: LlamaToken, ids: &mut Vec<LlamaToken>) {
    if arch == ARCH && ids.len() >= 2 && ids[0] == bos && ids[1] == bos {
        ids.remove(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[i32]) -> Vec<LlamaToken> {
        v.iter().map(|&t| LlamaToken(t)).collect()
    }

    #[test]
    fn glimmer_duplicate_bos_collapses_once() {
        let bos = LlamaToken(200000);
        let mut doubled = ids(&[200000, 200000, 200022]);
        collapse_leading_bos(ARCH, bos, &mut doubled);
        assert_eq!(doubled, ids(&[200000, 200022]));
        for single in [
            ids(&[200000, 200022]),
            ids(&[200000]),
            ids(&[]),
            ids(&[5, 200000]),
        ] {
            let mut kept = single.clone();
            collapse_leading_bos(ARCH, bos, &mut kept);
            assert_eq!(kept, single);
        }
    }

    #[test]
    fn other_architectures_keep_duplicate_bos() {
        for arch in ["llama4", "llama", "qwen3", ""] {
            let mut doubled = ids(&[1, 1, 7]);
            collapse_leading_bos(arch, LlamaToken(1), &mut doubled);
            assert_eq!(doubled, ids(&[1, 1, 7]));
        }
    }
}
