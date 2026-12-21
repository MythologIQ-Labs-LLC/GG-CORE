//! #335 development-only physical memory and timing probe (Linux, CPU).
//! Not part of the CPU equivalence runner and not qualification evidence.
//! Run with GG_CORE_GLIMMER_MODEL set, one mode per context, alternating.
use super::LlamaBackendInner;
use super::{add_one, decode};
use crate::engine::gguf::GgufConfig;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::token::LlamaToken;
use std::time::Instant;

fn kib(text: &str, key: &str) -> u64 {
    text.lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Resident and private memory in KiB plus glibc heap accounting in bytes.
fn snapshot(label: &str, mode: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    // SAFETY: mallinfo2 only reads glibc allocator statistics.
    let mi = unsafe { libc::mallinfo2() };
    eprintln!(
        "GG335M mem mode={mode} at={label} vmrss_kib={} rss_anon_kib={} rss_file_kib={} \
         private_dirty_kib={} vmhwm_kib={} heap_inuse_b={} heap_mmap_b={} heap_free_b={}",
        kib(&status, "VmRSS:"),
        kib(&status, "RssAnon:"),
        kib(&status, "RssFile:"),
        kib(&rollup, "Private_Dirty:"),
        kib(&status, "VmHWM:"),
        mi.uordblks,
        mi.hblkhd,
        mi.fordblks,
    );
}

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn prompt() -> String {
    use std::fmt::Write;
    let mut prompt = String::new();
    for i in 0..1500 {
        writeln!(prompt, "Station {i}: beacon interval {}.", (i * 37) % 251).unwrap();
    }
    prompt
}

fn greedy_decode(ctx: &mut llama_cpp_2::context::LlamaContext<'_>, start: usize, n: usize) {
    for pos in start..start + n {
        let logits = ctx.get_logits();
        let id = logits
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        let mut batch = LlamaBatch::new(1, 1);
        let token = LlamaToken(i32::try_from(id).unwrap());
        add_one(&mut batch, token, i32::try_from(pos).unwrap()).unwrap();
        decode(ctx, &mut batch).unwrap();
    }
}

fn one_context(b: &LlamaBackendInner, tokens: &[LlamaToken], reduced: bool, n_dec: usize) {
    let mode = if reduced { "reduced" } else { "full" };
    snapshot("before_create", mode);
    let t = Instant::now();
    let mut ctx = b.create_context_with_swa(reduced).unwrap();
    let create_ms = t.elapsed().as_secs_f64() * 1e3;
    snapshot("after_create", mode);
    let t = Instant::now();
    assert!(b.prefill(&mut ctx, tokens, None).unwrap());
    let prefill_s = t.elapsed().as_secs_f64();
    snapshot("after_prefill", mode);
    let t = Instant::now();
    greedy_decode(&mut ctx, tokens.len(), n_dec);
    let decode_s = t.elapsed().as_secs_f64();
    snapshot("after_decode", mode);
    drop(ctx);
    snapshot("after_drop", mode);
    // SAFETY: malloc_trim only returns free glibc heap pages to the OS.
    unsafe { libc::malloc_trim(0) };
    snapshot("after_trim", mode);
    eprintln!(
        "GG335M perf mode={mode} prompt={} create_ms={create_ms:.1} prefill_s={prefill_s:.2} \
         prefill_tok_s={:.2} decode_tokens={n_dec} decode_s={decode_s:.2} decode_tok_s={:.3}",
        tokens.len(),
        tokens.len() as f64 / prefill_s,
        n_dec as f64 / decode_s,
    );
}

#[test]
#[ignore = "development probe: requires pinned Glimmer model on an isolated CPU host"]
fn glimmer_swa_measure() {
    let path = std::env::var_os("GG_CORE_GLIMMER_MODEL").expect("set GG_CORE_GLIMMER_MODEL");
    let config = GgufConfig {
        n_ctx: 8192,
        n_gpu_layers: 0,
        n_threads: 4,
        n_contexts: 1,
        ..Default::default()
    };
    snapshot("before_load", "-");
    let b = LlamaBackendInner::load(std::path::Path::new(&path), &config).unwrap();
    snapshot("after_load", "-");
    let tokens = b.tokenize(&prompt()).unwrap();
    let n = env_usize("GG335_MEASURE_PROMPT", 2560).min(tokens.len());
    let n_dec = env_usize("GG335_MEASURE_DECODE", 16);
    for _ in 0..env_usize("GG335_MEASURE_REPS", 2) {
        for reduced in [false, true] {
            one_context(&b, &tokens[..n], reduced, n_dec);
        }
    }
}
