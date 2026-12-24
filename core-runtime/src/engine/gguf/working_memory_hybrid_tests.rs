//! Hybrid bound over the published Qwen4-35B-A3B GSQ-RCO metadata (read from
//! the pinned IQ3_XXS file header, revision 38e9fe26).

use std::collections::HashMap;

use super::*;

fn qwen4() -> HashMap<&'static str, String> {
    let recurrent: Vec<&str> = (0..41)
        .map(|i| {
            if i % 4 == 3 || i == 40 {
                "false"
            } else {
                "true"
            }
        })
        .collect();
    let ratios: Vec<&str> = (0..41)
        .map(|i| if i % 4 == 3 || i == 40 { "4" } else { "0" })
        .collect();
    let pairs = [
        ("block_count", "41"),
        ("nextn_predict_layers", "1"),
        ("embedding_length", "2048"),
        ("attention.head_count", "16"),
        ("attention.head_count_kv", "2"),
        ("attention.key_length", "256"),
        ("attention.value_length", "256"),
        ("ssm.conv_kernel", "4"),
        ("ssm.inner_size", "4096"),
        ("ssm.state_size", "128"),
        ("ssm.group_count", "16"),
        ("ssm.time_step_rank", "32"),
        ("hyper_connection.count", "4"),
        ("attention.indexer.head_count", "4"),
        ("attention.indexer.key_length", "128"),
        ("attention.indexer.top_k", "2048"),
        ("ple.layers", "[1]"),
        ("ple.ngram_size", "3"),
        ("ple.heads_per_ngram", "8"),
        ("ple.conv_kernel", "4"),
        ("embedding_length_per_layer_input", "128"),
    ];
    let mut meta: HashMap<_, _> = pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
    meta.insert(
        "attention.recurrent_layers",
        format!("[{}]", recurrent.join(", ")),
    );
    meta.insert(
        "attention.compress_ratios",
        format!("[{}]", ratios.join(", ")),
    );
    meta
}

fn dims_of(meta: &HashMap<&'static str, String>) -> Option<HybridDims> {
    hybrid_dims(&|key: &str| meta.get(key).cloned(), 248_320)
}

fn shape(n_ctx: u32) -> ContextShape {
    ContextShape {
        gpu_offload: true,
        ..ContextShape::new(n_ctx)
    }
}

#[test]
fn qwen4_metadata_reads_exactly() {
    let d = dims_of(&qwen4()).expect("qwen4 dims");
    assert_eq!(
        (d.n_layer, d.attn_layers, d.kpool, d.top_k),
        (40, 10, 4, 2048)
    );
    assert_eq!(d.ple, Some([1, 3, 8, 4, 128]));
}

#[test]
fn caches_match_the_upstream_allocation_formulas() {
    let d = dims_of(&qwen4()).expect("qwen4 dims");
    let attention = 10 * 8192 * 2 * (256 + 256) * 2;
    let indexer = 10 * 8192 * (2 * 128) * 2;
    let recurrent = 30 * (3 * (4096 + 2 * 16 * 128) + 128 * 4096) * 4;
    let ple = 3 * 3 * 4 * 2048 * 4;
    assert_eq!(
        caches(&d, 8192),
        Some(attention + indexer + recurrent + ple)
    );
}

#[test]
fn estimate_is_finite_monotonic_and_pads_the_cache() {
    let d = dims_of(&qwen4()).expect("qwen4 dims");
    let at = |n| hybrid_estimate(&d, 20_000, &shape(n));
    assert!(at(8192) < 4 << 30, "8K bound {}", at(8192));
    assert!(at(8192) < at(16384) && at(16384) < at(32768));
    assert_eq!(at(8000), at(8192), "kv_size is n_ctx padded to 256");
    assert!(at(8192) > caches(&d, 8192).unwrap() as usize);
}

#[test]
fn unmodelled_shapes_are_inadmissible() {
    let d = dims_of(&qwen4()).expect("qwen4 dims");
    let q8 = ContextShape {
        kv_type: KvCacheKind::Q8_0,
        ..shape(8192)
    };
    assert_eq!(hybrid_estimate(&d, 0, &q8), usize::MAX);
    assert_eq!(hybrid_estimate(&d, 0, &shape(0)), usize::MAX);
    assert_eq!(hybrid_estimate(&d, u64::MAX, &shape(8192)), usize::MAX);
}

#[test]
fn metadata_llama_cpp_would_reject_has_no_dims() {
    let cases: [(&str, &str); 9] = [
        ("ssm.conv_kernel", "1"),
        ("hyper_connection.count", "1"),
        ("attention.indexer.top_k", "2047"),
        ("attention.compress_ratios", "[0, 4, 8]"),
        ("attention.recurrent_layers", "[true, false]"),
        ("attention.recurrent_layers", "[true, maybe]"),
        ("attention.head_count_kv", "[2, 2]"),
        ("ple.layers", "[1, 2]"),
        ("attention.indexer.key_length", "0"),
    ];
    for (key, value) in cases {
        let mut meta = qwen4();
        meta.insert(key, value.to_owned());
        assert!(dims_of(&meta).is_none(), "{key} = {value}");
    }
    for key in [
        "ssm.inner_size",
        "attention.indexer.head_count",
        "ple.ngram_size",
        "embedding_length",
    ] {
        let mut meta = qwen4();
        meta.remove(key);
        assert!(dims_of(&meta).is_none(), "missing {key}");
    }
}

#[test]
fn interval_layout_and_absent_ple_are_supported() {
    let mut meta = qwen4();
    meta.remove("attention.recurrent_layers");
    for key in [
        "ple.layers",
        "ple.ngram_size",
        "ple.heads_per_ngram",
        "ple.conv_kernel",
    ] {
        meta.remove(key);
    }
    let d = dims_of(&meta).expect("interval dims");
    assert_eq!((d.attn_layers, d.ple), (10, None));
}
