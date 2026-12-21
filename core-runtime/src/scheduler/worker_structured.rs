//! Structured unary worker. No new transport, execution authority or
//! independent scheduler. Native task owns the model lease and reservation
//! even if its awaiting worker is dropped (#219).

use super::queue::StructuredQueuedRequest;
use super::worker_pool::WorkerCtx;
use crate::engine::{
    inference::{InferenceError, InferenceResult},
    InferenceEngine, StopControl,
};
use crate::memory::ResourceLimits;
use crate::security::SecurityPipeline;
use std::sync::Arc;

#[cfg(feature = "gguf")]
#[path = "worker_structured_egress.rs"]
mod egress;

type ResultValue = Result<InferenceResult, InferenceError>;

/// Run one structured request and answer its caller exactly once. Emits the
/// same stop trace, telemetry and registry statistics as the main path.
pub(super) async fn execute(ctx: &WorkerCtx, mut work: StructuredQueuedRequest) {
    let Some(tx) = work.request.response_tx.take() else {
        return;
    };
    let model_id = work.request.model_id.clone();
    let queue_id = work.request.id;
    let control = work.request.stop_control();
    let start = std::time::Instant::now();
    let result = run_admitted(ctx, work).await;
    // A stop during egress or while the native task returned wins over success.
    let result = match control.stop_error() {
        Some(error) => Err(error),
        None => result,
    };
    let latency_ms = start.elapsed().as_millis() as u64;
    super::worker::trace_stop_release(&result, &control, queue_id, latency_ms);
    let (lifecycle, registry) = (ctx.lifecycle.as_deref(), ctx.registry.as_deref());
    super::worker::record_result(&result, &model_id, latency_ms, lifecycle, registry).await;
    let _ = tx.send(result.map_err(queue_error));
}

// Preserve the reserved reason across the existing string-only queue.
fn queue_error(error: InferenceError) -> String {
    use crate::engine::structured::TOKEN_LIMIT;
    match error {
        InferenceError::ExecutionFailed(reason) if reason == TOKEN_LIMIT => reason,
        other => other.to_string(),
    }
}

/// Refuse unless both the security pipeline and resource limits are
/// attached, then execute on the blocking pool with an owned reactor.
async fn run_admitted(ctx: &WorkerCtx, work: StructuredQueuedRequest) -> ResultValue {
    let (Some(limits), Some(security)) = (ctx.limits.as_ref(), ctx.security.as_ref()) else {
        return Err(InferenceError::SecurityRejected(
            "structured inference requires security and resource admission".into(),
        ));
    };
    let engine = Arc::clone(&ctx.engine);
    let limits = limits.clone();
    let security = Arc::clone(security);
    let span = super::worker::stop_scope(work.request.id, false);
    super::worker::run_blocking_admitted(None, move || {
        let _entered = span.enter();
        super::worker::block_on_native(run(&engine, &limits, &security, work))
    })
    .await
    .unwrap_or_else(|_| {
        Err(InferenceError::ExecutionFailed(
            "structured native task failed".into(),
        ))
    })
}

fn stop_check(control: &StopControl) -> Result<(), InferenceError> {
    control.stop_error().map_or(Ok(()), Err)
}

#[cfg(not(feature = "gguf"))]
async fn run(
    _engine: &InferenceEngine,
    _limits: &ResourceLimits,
    _security: &SecurityPipeline,
    work: StructuredQueuedRequest,
) -> ResultValue {
    let StructuredQueuedRequest { request, contract } = work;
    drop(contract); // no native grammar backend in this build
    stop_check(&request.stop_control())?;
    Err(InferenceError::InvalidParams(
        "native structured GGUF support is not compiled".into(),
    ))
}

#[cfg(feature = "gguf")]
async fn run(
    engine: &InferenceEngine,
    limits: &ResourceLimits,
    security: &SecurityPipeline,
    work: StructuredQueuedRequest,
) -> ResultValue {
    let request = work.request;
    let control = request.stop_control();
    stop_check(&control)?;
    super::worker_ingress::scan_texts(Some(security), &request.model_id, &[&request.prompt])
        .map_err(InferenceError::SecurityRejected)?;
    let model = engine
        .admit_structured(
            &request.model_id,
            &request.prompt,
            &request.params,
            &control,
        )
        .await?;
    let (bytes, _guard) = native::reserve(model.as_ref(), limits, &request.model_id)?;
    stop_check(&control)?;
    let generated = native::generate(model.as_ref(), &request, &work.contract, &control, bytes);
    stop_check(&control)?;
    let generated = generated.map_err(generation_error)?;
    let output = egress::validate(security, &request.model_id, &work.contract, generated)?;
    stop_check(&control)?;
    Ok(output)
}

#[cfg(feature = "gguf")]
fn generation_error(error: crate::engine::InferenceError) -> InferenceError {
    use crate::engine::structured::TOKEN_LIMIT;
    match error {
        crate::engine::InferenceError::OutputFiltered { reason } if reason == TOKEN_LIMIT => {
            InferenceError::ExecutionFailed(reason)
        }
        _ => InferenceError::ExecutionFailed("structured generation failed".into()),
    }
}

#[cfg(feature = "gguf")]
mod native {
    use super::{InferenceError, ResourceLimits, StopControl};
    use crate::engine::InferenceError as EngineError;
    use crate::engine::{structured::StructuredContract, GenerationResult, GgufGenerator, Model};
    use crate::memory::ResourceGuard;
    use crate::scheduler::QueuedRequest;

    /// Provisional scratch reservation for bounded grammar, token candidates
    /// and document processing. This is an accounting allowance, NOT a proven
    /// native peak allocation ceiling. Native qualification is still needed.
    const STRUCTURED_SCRATCH_BYTES: usize = 64 * 1024 * 1024;

    /// Reserve the exact instance's working memory plus scratch under the
    /// shared total/per-call/concurrency limits. The guard must outlive
    /// generation and egress.
    pub(super) fn reserve(
        model: &dyn Model,
        limits: &ResourceLimits,
        model_id: &str,
    ) -> Result<(usize, ResourceGuard), InferenceError> {
        let bytes = model
            .working_memory_estimate()
            .filter(|bytes| *bytes != usize::MAX)
            .and_then(|bytes| bytes.checked_add(STRUCTURED_SCRATCH_BYTES))
            .ok_or_else(|| {
                InferenceError::ExecutionFailed(
                    "structured working memory cannot be bounded".into(),
                )
            })?;
        let guard = limits.try_acquire_working(bytes).map_err(|error| {
            crate::telemetry::record_admission_rejection(model_id, &error.to_string());
            InferenceError::ExecutionFailed("structured working memory admission refused".into())
        })?;
        Ok((bytes, guard))
    }

    pub(super) fn generate(
        model: &dyn Model,
        request: &QueuedRequest,
        contract: &StructuredContract,
        control: &StopControl,
        bytes: usize,
    ) -> Result<GenerationResult, EngineError> {
        let generator = model
            .as_any()
            .downcast_ref::<GgufGenerator>()
            .ok_or_else(|| EngineError::CapabilityNotSupported("structured backend".into()))?;
        let mut config = request.params.to_config();
        config.max_memory_bytes = Some(bytes);
        let stop = || control.should_stop();
        generator.generate_structured_unfiltered(&request.prompt, &config, contract, Some(&stop))
    }
}

#[cfg(test)]
#[path = "worker_structured_tests.rs"]
mod tests;
