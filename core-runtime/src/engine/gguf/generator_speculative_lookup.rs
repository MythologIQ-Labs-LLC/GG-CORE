//! Model-free prompt lookup using the same leased verifier as draft models.
use super::*;

impl GgufGenerator {
    pub(crate) async fn speculative_lookup(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        run: SpeculativeRun<'_>,
        stop: StopCheck<'_>,
    ) -> Result<Option<GenerationResult>, InferenceError> {
        use crate::engine::adaptive_speculative::prompt_lookup::PromptLookupDraft;

        config.validate()?;
        crate::engine::InferenceInput::Text(prompt.to_owned()).validate()?;
        let Some(target) = self.inner.as_deref() else {
            return Ok(None);
        };
        let Some(scratch) = self.speculative_scratch_estimate(self, run.config.max_draft_tokens)
        else {
            return Ok(None);
        };
        if !deterministic_sampling(config)
            || config.max_memory_bytes.is_some_and(|cap| scratch > cap)
            || run.config.prompt_lookup_ngram == 0
        {
            return Ok(None);
        }
        let ids: Vec<u32> = target
            .tokenize(prompt)?
            .iter()
            .map(|t| t.0 as u32)
            .collect();
        if !fits_context(
            target.shape.n_ctx,
            ids.len(),
            config.max_tokens.unwrap_or(256) as usize,
            run.config.max_draft_tokens,
        ) {
            return Ok(None);
        }
        let Some(lease) = self.lease_bound(stop, MAX_LEASE_WAIT, None)? else {
            return Ok(Some(cancelled()));
        };
        let replay = Replay {
            config: config.clone(),
            prompt_len: ids.len(),
        };
        let mut kv = LeasedKv::new(lease, Some(replay))?;
        if !kv.prime(&ids, stop)? {
            return Ok(Some(cancelled()));
        }
        let verifier = LeasedTarget::new(kv, target);
        let drafter =
            PromptLookupDraft::new(run.config.prompt_lookup_ngram, run.config.max_draft_tokens);
        let (tokens, reason) = execute(&drafter, &verifier, config, run, &ids, stop).await?;
        target
            .generation_result(&tokens, reason, ids.len())
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::gguf::{test_fixture, GgufConfig};
    use crate::models::speculative_config::AdaptiveMode;

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn lookup_uses_one_prepared_slot_and_obeys_budget() {
        let Some(path) = test_fixture::real_model() else {
            return;
        };
        let _serial = test_fixture::serial();
        let model = GgufGenerator::load(
            "lookup".into(),
            path,
            &GgufConfig {
                n_ctx: 1024,
                n_threads: 4,
                n_contexts: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let policy = AdaptiveSpeculativeConfig {
            enabled: true,
            mode: AdaptiveMode::Balanced,
            ..Default::default()
        };
        let telemetry = SpeculativeTelemetry::new();
        let run = SpeculativeRun {
            config: &policy,
            telemetry: &telemetry,
        };
        let prompt = "The quick brown fox. The quick brown fox. The quick brown";
        let mut config = InferenceConfig {
            temperature: 0.0,
            top_k: 1,
            max_tokens: Some(24),
            ..Default::default()
        };
        config.max_memory_bytes = Some(0);
        assert!(model
            .speculative_lookup(prompt, &config, run, None)
            .await
            .unwrap()
            .is_none());
        config.max_memory_bytes = None;
        let before = crate::engine::gguf::backend::contexts_created_here();
        let output = model
            .speculative_lookup(prompt, &config, run, None)
            .await
            .unwrap()
            .expect("lookup eligible");
        let plain = model.run_unary(prompt, &config, None).unwrap();
        assert_eq!(output.text, plain.text);
        assert_eq!(output.tokens_generated, plain.tokens_generated);
        assert_eq!(output.finish_reason, plain.finish_reason);
        assert_eq!(
            crate::engine::gguf::backend::contexts_created_here(),
            before
        );
    }
}
