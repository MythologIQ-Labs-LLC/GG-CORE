//! Structured unary worker. No new transport, execution authority or
//! independent scheduler. Native task owns the model lease and reservation
//! even if its awaiting worker is dropped (#219).

use super::queue::StructuredQueuedRequest;
use crate::engine::{
    inference::{InferenceError, InferenceResult},
    InferenceEngine,
};
use crate::memory::ResourceLimits;
use crate::security::SecurityPipeline;
use std::sync::Arc;

#[cfg(feature = "gguf")]
#[path = "worker_structured_egress.rs"]
mod egress;

type ResultValue = Result<InferenceResult, InferenceError>;

pub(super) async fn execute(
    engine: &Arc<InferenceEngine>,
    limits: Option<&ResourceLimits>,
    security: Option<&Arc<SecurityPipeline>>,
    mut work: StructuredQueuedRequest,
) {
    let Some(tx) = work.request.response_tx.take() else {
        return;
    };
    let model_id = work.request.model_id.clone();
    let control = work.request.stop_control();
    let start = std::time::Instant::now();
    let result = match (limits, security) {
        (Some(limits), Some(security)) => {
            let engine = Arc::clone(engine);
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
        _ => Err(InferenceError::SecurityRejected(
            "structured inference requires security and resource admission".into(),
        )),
    };
    // A stop during egress or while the native task returned wins over success.
    let result = match control.stop_error() {
        Some(error) => Err(error),
        None => result,
    };
    match &result {
        Ok(value) => crate::telemetry::record_request_success(
            &model_id,
            start.elapsed().as_millis() as u64,
            value.tokens_generated as u64,
        ),
        Err(error) => crate::telemetry::record_request_failure(&model_id, &error.to_string()),
    }
    let _ = tx.send(result.map_err(|error| error.to_string()));
}

#[cfg(not(feature = "gguf"))]
async fn run(
    _engine: &InferenceEngine,
    _limits: &ResourceLimits,
    _security: &SecurityPipeline,
    work: StructuredQueuedRequest,
) -> ResultValue {
    drop(work.contract);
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
    use crate::engine::GgufGenerator;
    let request = work.request;
    let control = request.stop_control();
    if let Some(error) = control.stop_error() {
        return Err(error);
    }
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
    let generator = model
        .as_any()
        .downcast_ref::<GgufGenerator>()
        .ok_or_else(|| InferenceError::InvalidParams("unsupported structured backend".into()))?;

    // Provisional scratch reservation for bounded grammar, token candidates
    // and document processing. This is an accounting allowance, NOT a proven
    // native peak allocation ceiling. Native qualification is still needed.
    const STRUCTURED_SCRATCH_BYTES: usize = 64 * 1024 * 1024;
    let bytes = model
        .working_memory_estimate()
        .filter(|bytes| *bytes != usize::MAX)
        .and_then(|bytes| bytes.checked_add(STRUCTURED_SCRATCH_BYTES))
        .ok_or_else(|| {
            InferenceError::ExecutionFailed("structured working memory cannot be bounded".into())
        })?;
    let _guard = limits.try_acquire_working(bytes).map_err(|error| {
        crate::telemetry::record_admission_rejection(&request.model_id, &error.to_string());
        InferenceError::ExecutionFailed("structured working memory admission refused".into())
    })?;
    if let Some(error) = control.stop_error() {
        return Err(error);
    }
    let mut config = request.params.to_config();
    config.max_memory_bytes = Some(bytes);
    let stop = || control.should_stop();
    let generated = generator.generate_structured_unfiltered(
        &request.prompt,
        &config,
        &work.contract,
        Some(&stop),
    );
    if let Some(error) = control.stop_error() {
        return Err(error);
    }
    let generated = generated
        .map_err(|_| InferenceError::ExecutionFailed("structured generation failed".into()))?;
    let output = egress::validate(security, &request.model_id, &work.contract, generated)?;
    if let Some(error) = control.stop_error() {
        return Err(error);
    }
    Ok(output)
}
