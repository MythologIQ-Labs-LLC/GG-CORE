//! Capability snapshot: separation of compiled, loaded, hardware, qualified
//! and operator facts; truthful loaded paths; real configuration values.

use std::sync::Arc;

use super::*;
use crate::engine::{
    GenerationResult, InferenceConfig, InferenceError as EngineError, InferenceInput,
    InferenceOutput,
};
use crate::memory::{ResourceLimits, ResourceLimitsConfig};
use crate::models::{ModelMetadata, ModelRegistry};

/// A model of no known backend type declaring `caps`.
struct Declares(&'static [InferenceCapability]);

#[async_trait::async_trait]
impl Model for Declares {
    fn model_id(&self) -> &str {
        "declares"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        self.0
    }
    fn memory_usage(&self) -> usize {
        100
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, EngineError> {
        Ok(InferenceOutput::Generation(GenerationResult {
            text: String::new(),
            tokens_generated: 0,
            finish_reason: crate::engine::FinishReason::MaxTokens,
            prompt_tokens: None,
        }))
    }
    async fn unload(&mut self) -> Result<(), EngineError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn rig(limits: Option<ResourceLimits>) -> (ModelLifecycle, Arc<InferenceEngine>) {
    let engine = Arc::new(InferenceEngine::new(4096));
    let lifecycle = ModelLifecycle::new(Arc::new(ModelRegistry::new()), Arc::clone(&engine));
    let lifecycle = match limits {
        Some(l) => lifecycle.with_resource_limits(l),
        None => lifecycle,
    };
    (lifecycle, engine)
}

fn meta(name: &str) -> ModelMetadata {
    ModelMetadata {
        name: name.into(),
        size_bytes: 100,
    }
}

#[tokio::test]
async fn unknown_backend_capabilities_are_declared_only_never_serving() {
    let (lc, engine) = rig(None);
    let caps: &'static [InferenceCapability] = &[
        InferenceCapability::TextGeneration,
        InferenceCapability::NamedEntityRecognition,
    ];
    let handle = lc
        .load("m".into(), meta("m"), Arc::new(Declares(caps)))
        .await
        .unwrap();
    let snap = capability_snapshot(&lc, &engine, true).await;
    assert_eq!(snap.loaded.len(), 1);
    let m = &snap.loaded[0];
    assert_eq!((m.model_id.as_str(), m.handle_id), ("m", handle.id()));
    assert_eq!(m.backend, None);
    assert!(
        m.paths.is_empty(),
        "no serving claim without a known backend"
    );
    let cpu_gen = ServingPath::new(InferenceTask::TextGeneration, ExecutionTarget::Cpu);
    assert_eq!(m.declared_only_paths, vec![cpu_gen], "NER has no task cell");
}

#[tokio::test]
async fn hardware_and_compiled_paths_never_become_qualified_or_loaded() {
    let (lc, engine) = rig(None);
    let snap = capability_snapshot(&lc, &engine, true).await;
    assert!(snap.loaded.is_empty());
    assert!(snap.qualified.is_empty());
    assert!(snap.hardware.logical_cpus >= 1);
    assert_eq!(snap.hardware.accelerators, None, "not reported");
    assert_eq!(snap.compiled, compiled_backend_capabilities());
    assert_eq!(snap.schema_version, CAPABILITY_SCHEMA_VERSION);
    let json = serde_json::to_string(&snap).unwrap();
    let has_cuda = json.contains("\"target\":\"cuda\"");
    let has_metal = json.contains("\"target\":\"metal\"");
    assert_eq!(has_cuda, cfg!(feature = "gguf-cuda"));
    assert_eq!(
        has_metal,
        cfg!(all(feature = "gguf-metal", target_os = "macos"))
    );
    // A compiled native target is still not a loaded, ready or qualified
    // model/accelerator. Hardware facts remain unknown without an installed probe.
    assert!(snap.loaded.is_empty());
    assert!(snap.qualified.is_empty());
    assert!(snap.compiled.iter().all(|c| c.qualified_paths.is_empty()));
}

#[tokio::test]
async fn operator_constraints_come_from_the_running_configuration() {
    let (lc, engine) = rig(None);
    let open = capability_snapshot(&lc, &engine, false).await.operator;
    assert!(
        !open.auth_required,
        "read from the handler config, not hardcoded"
    );
    assert_eq!(open.budget, None, "no budget configured");
    assert!(open.offline_only && !open.network_listener);

    let limits = ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 64,
        max_total_memory: 4096,
        max_concurrent: 2,
    });
    let (lc, engine) = rig(Some(limits));
    let budgeted = capability_snapshot(&lc, &engine, true).await.operator;
    assert!(budgeted.auth_required);
    let budget = budgeted.budget.expect("configured");
    assert_eq!(budget.max_total_memory, 4096);
}

#[tokio::test]
async fn an_engine_model_without_a_lifecycle_handle_is_omitted() {
    let (lc, engine) = rig(None);
    let caps: &'static [InferenceCapability] = &[InferenceCapability::Embedding];
    let handle = crate::models::ModelHandle::new(9_999);
    engine
        .register_model("orphan".into(), handle, Arc::new(Declares(caps)))
        .await;
    let snap = capability_snapshot(&lc, &engine, true).await;
    assert!(
        snap.loaded.is_empty(),
        "not registered through the lifecycle"
    );
}

#[test]
fn a_detected_backend_serves_only_its_compiled_declared_paths() {
    let cpu = |task| ServingPath::new(task, ExecutionTarget::Cpu);
    let onnx = RuntimeBackendCapabilities {
        schema_version: CAPABILITY_SCHEMA_VERSION,
        backend: BackendKind::Onnx,
        model_formats: vec!["onnx".into()],
        compiled_paths: vec![cpu(InferenceTask::Embedding)],
        supports_streaming: false,
        supports_kv_cache: false,
        qualified_paths: Vec::new(),
    };
    let declared = [InferenceTask::TextGeneration, InferenceTask::Embedding];
    let entry = loaded_entry("e".into(), 7, Some(BackendKind::Onnx), &declared, &[onnx]);
    assert_eq!(entry.backend, Some(BackendKind::Onnx));
    assert_eq!(
        entry.paths,
        vec![cpu(InferenceTask::Embedding)],
        "no ONNX generation"
    );
    assert!(entry.declared_only_paths.is_empty());
    let missing = loaded_entry("g".into(), 8, Some(BackendKind::Gguf), &declared, &[]);
    assert!(
        missing.paths.is_empty(),
        "a backend absent from the catalog serves nothing"
    );
}

#[test]
fn existing_ipc_hardware_shape_remains_unchanged_after_profile_integration() {
    let hardware = hardware_facts();
    let value = serde_json::to_value(&hardware).expect("hardware facts JSON");
    let object = value.as_object().expect("hardware facts object");
    assert_eq!(
        object.len(),
        2,
        "do not silently change the versioned capability response contract"
    );
    assert!(object.contains_key("logical_cpus"));
    assert_eq!(object.get("accelerators"), Some(&serde_json::Value::Null));
    assert!(hardware.logical_cpus >= 1);
}

#[tokio::test]
async fn engine_replacement_under_same_id_is_not_attributed_to_old_handle() {
    let (lc, engine) = rig(None);
    let old = lc
        .load(
            "m".into(),
            meta("m"),
            Arc::new(Declares(&[InferenceCapability::TextGeneration])),
        )
        .await
        .unwrap();
    engine
        .register_model(
            "m".into(),
            crate::models::ModelHandle::new(999),
            Arc::new(Declares(&[InferenceCapability::Embedding])),
        )
        .await;
    assert_eq!(lc.get_handle("m").await, Some(old));
    assert!(capability_snapshot(&lc, &engine, true)
        .await
        .loaded
        .is_empty());
}

#[tokio::test]
async fn reload_observes_the_new_instance_and_handle_together() {
    let (lc, engine) = rig(None);
    let old = lc
        .load(
            "m".into(),
            meta("m"),
            Arc::new(Declares(&[InferenceCapability::TextGeneration])),
        )
        .await
        .unwrap();
    lc.unload("m").await.unwrap();
    let new = lc
        .load(
            "m".into(),
            meta("m"),
            Arc::new(Declares(&[InferenceCapability::Embedding])),
        )
        .await
        .unwrap();
    assert_ne!(old, new);
    let snapshot = capability_snapshot(&lc, &engine, true).await;
    assert_eq!(snapshot.loaded.len(), 1);
    assert_eq!(snapshot.loaded[0].handle_id, new.id());
    assert_eq!(
        snapshot.loaded[0].declared_only_paths,
        vec![ServingPath::new(
            InferenceTask::Embedding,
            ExecutionTarget::Cpu
        )]
    );
}
