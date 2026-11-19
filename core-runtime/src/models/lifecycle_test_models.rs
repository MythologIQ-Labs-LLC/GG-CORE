//! Test-only model doubles shared by the lifecycle release, teardown and
//! destructor-failure tests (#219).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use super::resident_tests::{meta, Weights};
use super::ModelLifecycle;
use crate::engine::{
    FinishReason, GenerationResult, InferenceCapability, InferenceConfig, InferenceError,
    InferenceInput, InferenceOutput, Model,
};

/// Load `id` and keep a clone of the model, standing in for an in-flight
/// request that still holds it.
pub(super) async fn load_held(lc: &ModelLifecycle, id: &str, bytes: usize) -> Arc<dyn Model> {
    let model: Arc<dyn Model> = Arc::new(Weights(bytes));
    lc.load(id.into(), meta(id, bytes as u64), Arc::clone(&model))
        .await
        .expect("load");
    model
}

pub(super) struct PanickingWeights {
    pub(super) bytes: usize,
    pub(super) destructor_started: Arc<AtomicBool>,
}

impl Drop for PanickingWeights {
    fn drop(&mut self) {
        self.destructor_started.store(true, Ordering::SeqCst);
        panic!("intentional model destructor panic");
    }
}

#[async_trait::async_trait]
impl Model for PanickingWeights {
    fn model_id(&self) -> &str {
        "panic"
    }

    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }

    fn memory_usage(&self) -> usize {
        self.bytes
    }

    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError> {
        Ok(InferenceOutput::Generation(GenerationResult {
            text: String::new(),
            tokens_generated: 0,
            finish_reason: FinishReason::Stop,
        }))
    }

    async fn unload(&mut self) -> Result<(), InferenceError> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A backend whose native destructor blocks until the test releases it.
pub(super) struct BlockingDropWeights {
    pub(super) bytes: usize,
    pub(super) started: Mutex<Option<mpsc::Sender<()>>>,
    pub(super) release: Mutex<mpsc::Receiver<()>>,
}

impl Drop for BlockingDropWeights {
    fn drop(&mut self) {
        if let Some(started) = self.started.lock().unwrap().take() {
            let _ = started.send(());
        }
        let _ = self
            .release
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(30));
    }
}

#[async_trait::async_trait]
impl Model for BlockingDropWeights {
    fn model_id(&self) -> &str {
        "blocking-drop"
    }

    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }

    fn memory_usage(&self) -> usize {
        self.bytes
    }

    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError> {
        Err(InferenceError::ExecutionFailed("test double".into()))
    }

    async fn unload(&mut self) -> Result<(), InferenceError> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
