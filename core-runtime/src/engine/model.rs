//! Backend-neutral model abstraction.
//!
//! The inference registry holds `Arc<dyn Model>`, so GGUF and ONNX backends
//! share one home. `Model` is the superset of the ONNX surface;
//! `infer_cancellable` defaults to `infer` for backends without per-token
//! cancellation, and `as_any` supports the streaming downcast to a concrete
//! backend (a non-streaming backend simply fails the downcast).

use crate::engine::{InferenceCapability, InferenceConfig, InferenceError};
use crate::engine::{InferenceInput, InferenceOutput};
use crate::memory::{ResidentGuard, SlotAdmission};

/// A loaded inference model, independent of its file format / backend.
#[async_trait::async_trait]
pub trait Model: Send + Sync {
    fn model_id(&self) -> &str;
    fn capabilities(&self) -> &[InferenceCapability];
    fn memory_usage(&self) -> usize;

    /// Bytes one request may commit beyond the resident weights (KV cache,
    /// compute buffers), when the backend can derive it. Admission reserves
    /// this before the backend runs; `None` falls back to the configured
    /// per-request reservation.
    fn working_memory_estimate(&self) -> Option<usize> {
        None
    }

    /// Bytes one prepared execution slot (a persistent per-worker native
    /// context) commits, when the backend prepares slots at load. `None`:
    /// the backend keeps no persistent per-worker state (ONNX, mocks).
    fn prepared_slot_bytes(&self) -> Option<usize> {
        None
    }

    /// Prepare `capacity` execution slots once, before registration and
    /// after their bytes were reserved. `admission` is the crate-issued,
    /// single-use record of that reservation; the backend keeps it for
    /// [`Self::slots_admitted_by`]. Default: nothing to prepare.
    fn prepare_slots(
        &self,
        _capacity: usize,
        _admission: SlotAdmission,
    ) -> Result<(), InferenceError> {
        Ok(())
    }

    /// False when this model holds prepared slots whose bytes were not held
    /// by exactly `reservation` before allocation (an unadmitted public
    /// constructor, an unlimited load, or a dropped or swapped reservation).
    /// A limits-bearing lifecycle refuses such a model. Default: no slots.
    fn slots_admitted_by(&self, _reservation: Option<&ResidentGuard>) -> bool {
        true
    }

    /// True when dropping the last reference may block (for example, joining
    /// an in-flight slot refill). The lifecycle then drops it on a dedicated
    /// thread, never on an executor or the shared release supervisor.
    fn release_may_block(&self) -> bool {
        false
    }

    async fn infer(
        &self,
        input: &InferenceInput,
        config: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError>;

    /// Infer with optional per-token cancellation.
    ///
    /// Default delegates to `infer()` (ignoring the cancellation callback);
    /// backends that support per-token cancellation override this.
    async fn infer_cancellable(
        &self,
        input: &InferenceInput,
        config: &InferenceConfig,
        _is_cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<InferenceOutput, InferenceError> {
        self.infer(input, config).await
    }

    async fn unload(&mut self) -> Result<(), InferenceError>;

    /// Downcast support for streaming access to the concrete backend type.
    fn as_any(&self) -> &dyn std::any::Any;
}
