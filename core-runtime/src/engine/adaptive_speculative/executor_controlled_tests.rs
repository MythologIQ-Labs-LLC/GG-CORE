//! `run_controlled`: the serving-path contract (stop token excluded,
//! `max_tokens`, cancellation before every step), with model-free mocks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use async_trait::async_trait;

use super::AdaptiveSpeculativeExecutor;
use crate::engine::adaptive_speculative::heuristic::{
    AdaptiveVerificationScheduler, HeuristicConfidenceEstimator,
};
use crate::engine::adaptive_speculative::telemetry::SpeculativeTelemetry;
use crate::engine::adaptive_speculative::{
    BlockDraftModel, DraftBlock, TargetVerifier, VerificationPlan, VerificationResult,
};
use crate::engine::{FinishReason, InferenceError};
use crate::models::speculative_config::{AdaptiveMode, AdaptiveSpeculativeConfig};

/// Never drafts, so every step is one `generate_one`.
struct NoDraft;

#[async_trait]
impl BlockDraftModel for NoDraft {
    async fn draft(&self, _context: &[u32], _max: usize) -> Result<DraftBlock, InferenceError> {
        Ok(DraftBlock::from_tokens(vec![]))
    }
}

/// Emits a scripted token sequence; `extra_stop` is a second stop token.
struct Scripted {
    script: Mutex<Vec<u32>>,
    calls: AtomicUsize,
    eos: Option<u32>,
    extra_stop: Option<u32>,
}

impl Scripted {
    fn new(script: &[u32], eos: Option<u32>, extra_stop: Option<u32>) -> Self {
        let mut rev = script.to_vec();
        rev.reverse();
        Self {
            script: Mutex::new(rev),
            calls: AtomicUsize::new(0),
            eos,
            extra_stop,
        }
    }
}

#[async_trait]
impl TargetVerifier for Scripted {
    async fn verify(
        &self,
        _context: &[u32],
        _draft: &DraftBlock,
        _plan: &VerificationPlan,
    ) -> Result<VerificationResult, InferenceError> {
        Ok(VerificationResult::accept_all(0))
    }

    async fn generate_one(&self, _context: &[u32]) -> Result<u32, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.script.lock().unwrap().pop().unwrap_or(0))
    }

    fn eos_token(&self) -> Option<u32> {
        self.eos
    }

    fn is_stop_token(&self, token: u32) -> bool {
        Some(token) == self.eos || Some(token) == self.extra_stop
    }
}

async fn run(
    verifier: &Scripted,
    max: usize,
    stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> (Vec<u32>, FinishReason) {
    let config = AdaptiveSpeculativeConfig {
        enabled: true,
        mode: AdaptiveMode::Balanced,
        ..Default::default()
    };
    let estimator = HeuristicConfidenceEstimator::neutral();
    let scheduler = AdaptiveVerificationScheduler::new(config);
    let telemetry = SpeculativeTelemetry::new();
    let draft = NoDraft;
    let exec =
        AdaptiveSpeculativeExecutor::new(&draft, verifier, &estimator, &scheduler, &telemetry, 4);
    exec.run_controlled(&[100, 101], max, stop)
        .await
        .expect("run")
}

#[tokio::test]
async fn stop_token_ends_generation_and_is_not_returned() {
    let v = Scripted::new(&[1, 2, 9, 4], Some(9), None);
    assert_eq!(run(&v, 10, None).await, (vec![1, 2], FinishReason::Stop));
}

#[tokio::test]
async fn every_end_of_generation_token_stops() {
    let v = Scripted::new(&[1, 7, 2], Some(9), Some(7));
    assert_eq!(run(&v, 10, None).await, (vec![1], FinishReason::Stop));
}

#[tokio::test]
async fn max_tokens_bounds_the_output() {
    let v = Scripted::new(&[1, 2, 3, 4], None, None);
    assert_eq!(
        run(&v, 2, None).await,
        (vec![1, 2], FinishReason::MaxTokens)
    );
    let v = Scripted::new(&[1], None, None);
    assert_eq!(run(&v, 0, None).await, (vec![], FinishReason::MaxTokens));
    assert_eq!(v.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_stop_before_the_first_step_runs_nothing() {
    let v = Scripted::new(&[1, 2, 3], None, None);
    let always = || true;
    assert_eq!(
        run(&v, 10, Some(&always)).await,
        (vec![], FinishReason::Cancelled)
    );
    assert_eq!(v.calls.load(Ordering::SeqCst), 0, "no decode after a stop");
}

#[tokio::test]
async fn a_stop_between_steps_keeps_only_committed_tokens() {
    let v = Scripted::new(&[1, 2, 3, 4, 5], None, None);
    let polls = AtomicUsize::new(0);
    let after_two = || polls.fetch_add(1, Ordering::SeqCst) >= 2;
    assert_eq!(
        run(&v, 10, Some(&after_two)).await,
        (vec![1, 2], FinishReason::Cancelled)
    );
}

#[test]
fn default_stop_token_is_the_eos_token() {
    struct EosOnly;
    #[async_trait]
    impl TargetVerifier for EosOnly {
        async fn verify(
            &self,
            _c: &[u32],
            _d: &DraftBlock,
            _p: &VerificationPlan,
        ) -> Result<VerificationResult, InferenceError> {
            Ok(VerificationResult::accept_all(0))
        }
        async fn generate_one(&self, _c: &[u32]) -> Result<u32, InferenceError> {
            Ok(0)
        }
        fn eos_token(&self) -> Option<u32> {
            Some(5)
        }
    }
    assert!(EosOnly.is_stop_token(5));
    assert!(!EosOnly.is_stop_token(6));
}
