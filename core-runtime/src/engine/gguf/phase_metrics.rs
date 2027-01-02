//! Process totals for ordinary GGUF generation. Host wall times, including
//! batch assembly, without forcing GPU synchronization. No request labels.
use std::time::Duration;

use llama_cpp_2::context::LlamaContext;

fn nanos(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
}

// Inclusive sequence bounds are a span, not occupied cells or allocated bytes.
// Empty and unsupported observations must not be confused with a full cache.
fn span(first: i32, last: i32) -> Option<u64> {
    match (first, last) {
        (-1, -1) => Some(0),
        (a, b) if a >= 0 && b >= a => Some((b - a) as u64 + 1),
        _ => None,
    }
}

// A cache that holds every prompt position spans exactly the prompt.
fn retains_prompt(width: u64, total: usize) -> bool {
    width == total as u64
}

pub(super) fn prefilled(ctx: &LlamaContext<'_>, elapsed: Duration, total: usize, reused: usize) {
    let Some(fresh) = total.checked_sub(reused) else {
        return;
    };
    crate::telemetry::native_request_trace::prefilled(elapsed, total, reused);
    metrics::counter!("core_gguf_prefill_tokens_total").increment(fresh as u64);
    metrics::counter!("core_gguf_prefix_reused_tokens_total").increment(reused as u64);
    metrics::counter!("core_gguf_prefill_ns_total").increment(nanos(elapsed));
    let first = ctx.kv_cache_seq_pos_min(0);
    let last = ctx.kv_cache_seq_pos_max(0);
    // Recurrent and hybrid memory (Qwen4's gated layers) keep only the latest
    // position, so their span is not a KV measurement: count no sample.
    if let Some(width) = span(first, last).filter(|w| retains_prompt(*w, total)) {
        metrics::counter!("core_gguf_prefill_kv_span_total").increment(width);
        metrics::counter!("core_gguf_prefill_context_positions_total")
            .increment(ctx.n_ctx() as u64);
        metrics::counter!("core_gguf_prefill_kv_samples_total").increment(1);
    }
}

/// Aggregate locally so a token never takes a recorder lock. Only successful
/// one-token commits count. Sampling, EOG, unsent final tokens, stream waits
/// and text sanitization are outside these timings.
#[derive(Default)]
pub(super) struct Decode {
    commits: u64,
    elapsed: Duration,
}

impl Decode {
    pub(super) fn record(&mut self, duration: Duration) {
        self.commits += 1;
        self.elapsed = self.elapsed.saturating_add(duration);
    }
}

impl Drop for Decode {
    fn drop(&mut self) {
        crate::telemetry::native_request_trace::decoded(self.commits, self.elapsed);
        if self.commits != 0 {
            metrics::counter!("core_gguf_decode_commits_total").increment(self.commits);
            metrics::counter!("core_gguf_decode_ns_total").increment(nanos(self.elapsed));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_bounds_are_inclusive() {
        assert_eq!(span(-1, -1), Some(0));
        assert_eq!(span(-1, 0), None);
        assert_eq!(span(2, 1), None);
        assert_eq!(span(12, 12), Some(1));
        assert_eq!(span(12, 15), Some(4));
        assert_eq!(span(0, i32::MAX), Some(1 << 31));
    }

    #[test]
    fn only_a_cache_holding_the_whole_prompt_is_sampled() {
        assert!(retains_prompt(6031, 6031));
        // Recurrent or hybrid memory reports one retained position.
        assert!(!retains_prompt(1, 6031));
        assert!(!retains_prompt(0, 1));
    }

    #[test]
    fn early_exit_flushes_only_completed_commits() {
        use crate::telemetry::{MetricsStore, StoreRecorder};
        use std::sync::Arc;

        let store = Arc::new(MetricsStore::new());
        let recorder = StoreRecorder::new(store.clone());
        metrics::with_local_recorder(&recorder, || {
            drop(Decode::default());
            assert!(store.snapshot().counters.is_empty());
            let mut timing = Decode::default();
            timing.record(Duration::from_nanos(3));
            timing.record(Duration::from_nanos(11));
        });
        let counts = store.snapshot().counters;
        assert_eq!(counts["core_gguf_decode_commits_total"], 2);
        assert_eq!(counts["core_gguf_decode_ns_total"], 14);
        assert_eq!(nanos(Duration::MAX), u64::MAX);
    }
}
