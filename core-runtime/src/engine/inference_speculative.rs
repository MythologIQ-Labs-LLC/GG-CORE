//! Configuration and telemetry for governed adaptive speculation.
//! Serving paths use leased prepared slots, including embedded inference.

use crate::engine::InferenceEngine;

impl InferenceEngine {
    /// Enable/configure adaptive speculative decoding (B-21c). Off by default; the
    /// Embedded requests also support model-free prompt lookup when no draft
    /// resolves. All speculative serving uses the prepared pools.
    pub fn set_speculative_config(
        &mut self,
        config: crate::models::speculative_config::AdaptiveSpeculativeConfig,
    ) {
        self.spec_config = config;
    }

    /// Register a target -> draft model pair for speculative decoding (B-21c).
    /// Both ids must be registered models; the draft is the smaller model.
    pub async fn register_draft_pair(&self, target_id: String, draft_id: String) {
        self.draft_pairs.write().await.insert(target_id, draft_id);
    }

    /// Snapshot of live speculative telemetry (for `status`).
    pub fn speculative_snapshot(
        &self,
    ) -> crate::engine::adaptive_speculative::telemetry::SpeculativeSessionStats {
        self.spec_telemetry.snapshot()
    }

}

// Operator speculation on the worker's unary path (GG_CORE_SPECULATIVE).
#[path = "inference_speculative_controlled.rs"]
mod controlled;

#[cfg(test)]
mod b21d_security_tests {
    use crate::engine::InferenceEngine;

    /// B-21d / THREAT_MODEL §4.3 (Model Loading): speculation introduces no
    /// path-traversal surface. `register_draft_pair` takes model **ids**, not paths,
    /// and performs no load — a traversal-looking draft id is simply an unresolved id
    /// (inert until it names an already-registered, allowlist-validated model). The
    /// allowlist is enforced upstream in `models/loader.rs` at load time; the
    /// speculative path only looks up `Arc<dyn Model>` by id.
    #[tokio::test]
    async fn speculative_draft_pair_cannot_bypass_model_allowlist() {
        let engine = InferenceEngine::new(2048);
        engine
            .register_draft_pair("target".into(), "../../etc/passwd".into())
            .await;
        assert!(
            engine.get_model("../../etc/passwd").await.is_err(),
            "a traversal-looking draft id must never resolve to a loaded model"
        );
        assert!(
            engine.get_model("target").await.is_err(),
            "registering a draft pair must not load the target either"
        );
    }
}
