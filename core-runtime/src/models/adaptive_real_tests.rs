//! Real-model adaptive low -> high -> low, in-process (not over IPC).
//! Opt-in: `GG_ADAPTIVE_BASE` names a base path whose `models/` holds both
//! tiers; `GG_ADAPTIVE_LOW` / `GG_ADAPTIVE_HIGH` are their `models/`-relative
//! paths (for example a Qwen2.5-0.5B and a SmolLM2-1.7B GGUF). The evidence
//! records are synthetic planner input keyed to this process's real runtime
//! and environment digests and to boot-verified tier inventories; they are
//! NOT measurements. Prints `ADAPTIVE key=value` lines; no prompt text.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::engine::{InferenceEngine, InferenceParams};
use crate::memory::{ResourceLimits, ResourceLimitsConfig};
use crate::models::adaptive_policy::{AdaptiveSelectionPolicy, LoadedAdaptivePolicy};
use crate::models::adaptive_test_fixtures::{policy_value, tier};
use crate::models::evidence_test_fixtures::{catalog, digest_of, text_workload, RecordSpec};
use crate::models::integrity::hash_file;
use crate::models::lifecycle::ModelBackend;
use crate::models::transition::CanonicalPreparer;
use crate::models::{environment_identity, runtime_identity, ModelLoader, ModelRegistry};

const PROMPT: &str = "The three primary colors of light are";

fn note(step: &str, extra: &str) {
    eprintln!("ADAPTIVE step={step} {extra}");
}

async fn ask(engine: &InferenceEngine, id: &str) -> Result<String, String> {
    let params = InferenceParams {
        max_tokens: 16,
        temperature: 0.0,
        top_k: 1,
        top_p: 1.0,
        timeout_ms: Some(300_000),
        ..Default::default()
    };
    let flag = Arc::new(AtomicBool::new(false));
    engine
        .run_cancellable(id, PROMPT, &params, flag)
        .await
        .map(|r| r.output)
        .map_err(|e| e.to_string())
}

/// One tier: its digest, size and a single-weights inventory bound with the
/// daemon's loader (the boot-time verification path).
fn bound_tier(loader: &ModelLoader, base: &str, rel: &str) -> (String, u64, ArtifactSetBindingOut) {
    let full = std::path::Path::new(base).join(rel);
    let (sha256, _) = hash_file(&full).expect("hash tier");
    let size = std::fs::metadata(&full).expect("stat tier").len();
    let inventory = serde_json::to_vec(&json!({ "schema_version": 1, "assets": [
        { "role": "weights", "path": rel, "size_bytes": size, "sha256": sha256 }
    ]}))
    .unwrap();
    let mut source = ModelSource {
        relative_path: rel.into(),
        sha256: sha256.clone(),
        backend: ModelBackend::Gguf,
        artifact_set: None,
    };
    source
        .bind_artifact_set(loader, &inventory, &digest_of(&inventory))
        .expect("tier inventory binds");
    (sha256, size, source.artifact_set)
}

type ArtifactSetBindingOut = Option<crate::models::lifecycle::ArtifactSetBinding>;

fn spec(set: &ArtifactSetBindingOut, quality: u16, p95: u64, size: u64) -> RecordSpec {
    let mut spec = RecordSpec::new('a', quality, p95);
    spec.artifact_set = set.as_ref().expect("bound").sha256.clone();
    spec.runtime = runtime_identity::runtime_sha256().expect("runtime").into();
    spec.environment = environment_identity::cached_environment_sha256()
        .expect("environment")
        .into();
    spec.resident_bytes = size;
    spec.working_bytes = 512 << 20;
    spec
}

fn policy(low: &str, high: &str, low_sha: &str, high_sha: &str) -> AdaptiveSelectionPolicy {
    let mut value = policy_value(vec![tier("low", '1'), tier("high", '2')]);
    value["tiers"][0]["path"] = json!(low);
    value["tiers"][0]["sha256"] = json!(low_sha);
    value["tiers"][1]["path"] = json!(high);
    value["tiers"][1]["sha256"] = json!(high_sha);
    value["release_wait_ms"] = json!(120_000);
    AdaptiveSelectionPolicy::from_json(&serde_json::to_vec(&value).unwrap()).expect("policy")
}

/// The verified tiers, synthetic evidence for them and the policy.
fn loaded_policy(loader: &ModelLoader, base: &str, low: &str, high: &str) -> LoadedAdaptivePolicy {
    environment_identity::init_environment_identity("off", &crate::RuntimeConfig::default());
    let (low_sha, low_size, low_set) = bound_tier(loader, base, low);
    let (high_sha, high_size, high_set) = bound_tier(loader, base, high);
    let workload = text_workload();
    let records = [
        spec(&low_set, 6_000, 100, low_size),
        spec(&high_set, 9_000, 400, high_size),
    ];
    LoadedAdaptivePolicy {
        policy: policy(low, high, &low_sha, &high_sha),
        catalog: catalog(&records, &workload),
        workload,
        tier_sets: vec![low_set, high_set],
    }
}

fn context(
    base: &str,
    low: &str,
    high: &str,
) -> (AdaptiveContext, ResourceLimits, Arc<ModelLoader>) {
    let limits = ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 2 << 30,
        max_total_memory: 6 << 30,
        max_concurrent: 1,
    });
    let engine = Arc::new(InferenceEngine::new(32_768));
    let lifecycle = ModelLifecycle::new(Arc::new(ModelRegistry::new()), Arc::clone(&engine))
        .with_resource_limits(limits.clone());
    let loader = Arc::new(ModelLoader::new(base.into()));
    let ctx = AdaptiveContext {
        loaded: loaded_policy(&loader, base, low, high),
        lifecycle: Arc::new(lifecycle),
        engine,
        preparer: Arc::new(CanonicalPreparer {
            loader: Arc::clone(&loader),
            workers: 1,
        }),
        compiled: crate::models::backend_capabilities::compiled_backend_capabilities(),
        runtime_sha256: runtime_identity::runtime_sha256().map(str::to_string),
        environment_sha256: environment_identity::cached_environment_sha256().map(str::to_string),
        readings: crate::models::adaptive_executor::readings::host_readings(),
        gpu_layers: None,
    };
    (ctx, limits, loader)
}

async fn adapt(ctx: &AdaptiveContext, state: &mut ExecutorState, depth: usize, step: &str) {
    let started = Instant::now();
    let outcome = adaptive_step(ctx, state, depth, Instant::now()).await;
    let ms = started.elapsed().as_millis();
    note(
        step,
        &format!("queue_depth={depth} elapsed_ms={ms} outcome={outcome:?}"),
    );
    let switched = matches!(
        outcome,
        StepOutcome::Attempted {
            outcome: SwitchOutcome::Switched { .. },
            ..
        }
    );
    assert!(switched, "{outcome:?}");
}

/// Escalate under an idle queue, serve on high, de-escalate under pressure.
async fn round_trip(ctx: &AdaptiveContext, limits: &ResourceLimits) -> String {
    let lc = &ctx.lifecycle;
    let mut state = ExecutorState::new(Instant::now());
    adapt(ctx, &mut state, 0, "escalate").await;
    assert!(
        !lc.is_loaded("low").await,
        "low released before high loaded"
    );
    let high = ask(&ctx.engine, "high").await.expect("high answers");
    let budget = limits.current_memory();
    note(
        "high_serving",
        &format!("budget={budget} out_len={}", high.len()),
    );
    let pressure = ctx.loaded.policy.pressure_queue_depth;
    adapt(ctx, &mut state, pressure, "de_escalate").await;
    assert!(
        !lc.is_loaded("high").await,
        "high released before low reloaded"
    );
    ask(&ctx.engine, "low").await.expect("low answers again")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_model_adaptive_low_high_low() {
    let (Ok(base), Ok(low), Ok(high)) = (
        std::env::var("GG_ADAPTIVE_BASE"),
        std::env::var("GG_ADAPTIVE_LOW"),
        std::env::var("GG_ADAPTIVE_HIGH"),
    ) else {
        eprintln!("SKIP: set GG_ADAPTIVE_BASE, GG_ADAPTIVE_LOW and GG_ADAPTIVE_HIGH to run");
        return;
    };
    let (ctx, limits, loader) = context(&base, &low, &high);
    let lc = Arc::clone(&ctx.lifecycle);
    let wait = Duration::from_secs(60);
    crate::models::load_model_operated(&lc, &loader, &low, Some("low".into()), 1, wait)
        .await
        .expect("operator load of the low tier");
    let first = ask(&ctx.engine, "low").await.expect("low answers");
    let budget = limits.current_memory();
    note(
        "low_loaded",
        &format!("budget={budget} out_len={}", first.len()),
    );
    let last = round_trip(&ctx, &limits).await;
    let budget = limits.current_memory();
    note(
        "low_again",
        &format!("budget={budget} same_as_first={}", first == last),
    );
    assert_eq!(first, last, "greedy output of the low tier is unchanged");
    lc.unload("low").await.expect("final unload");
    let released = lc.wait_released("low", wait).await;
    let budget = limits.current_memory();
    note(
        "final_release",
        &format!("released={released:?} budget={budget}"),
    );
    assert_eq!(released, (true, 0));
    assert_eq!(budget, 0, "every tier's budget returned");
}
