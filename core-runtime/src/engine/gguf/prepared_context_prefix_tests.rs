//! Model-free prefix reuse decisions: boundary matching against the cold
//! N7 plan, scope and instance isolation, and full-reset fallbacks.

use super::*;

/// The calibration model on 4 threads with the default 512-token cap.
const INPUTS: PlanInputs = PlanInputs {
    threads: 4,
    model_bytes: 485_452_288,
    native_cap: 512,
};
const SCOPE: ReuseScope = [7; 32];
const OTHER: ReuseScope = [9; 32];
const INSTANCE: usize = 0x1000;

fn tokens(n: usize, salt: i32) -> Vec<i32> {
    (0..n as i32).map(|i| i.wrapping_mul(31) ^ salt).collect()
}

/// What a completed request leaves behind: its prompt batches plus one
/// single-token batch per decoded generated token.
fn retained_after(prompt: &[i32], generated: &[i32]) -> RetainedKv {
    let mut chunks = cold_plan(prompt.len(), INPUTS);
    let mut all = prompt.to_vec();
    for (i, &t) in generated.iter().enumerate() {
        chunks.push((prompt.len() + i, 1));
        all.push(t);
    }
    RetainedKv {
        scope: SCOPE,
        instance: INSTANCE,
        tokens: all,
        chunks,
    }
}

#[test]
fn cold_plan_tiles_the_prompt_with_schedule_chunks() {
    for n in [1, 5, 63, 64, 65, 511, 512, 513, 1500, 4000] {
        let plan = cold_plan(n, INPUTS);
        let mut next = 0;
        for &(start, len) in &plan {
            assert_eq!(start, next, "n={n}");
            assert!((1..=512).contains(&len), "n={n}");
            next += len;
        }
        assert_eq!(next, n, "n={n}");
    }
    assert!(cold_plan(0, INPUTS).is_empty());
    // A smaller native cap bounds every chunk.
    let small = PlanInputs {
        native_cap: 32,
        ..INPUTS
    };
    assert!(cold_plan(700, small).iter().all(|&(_, len)| len <= 32));
}

#[test]
fn shared_system_prompt_reuses_up_to_the_last_matching_boundary() {
    let system = tokens(1500, 0);
    let mut first = system.clone();
    first.extend(tokens(40, 1));
    let mut second = system.clone();
    second.extend(tokens(300, 2));
    let kept = retained_after(&first, &tokens(10, 3));
    let cold = cold_plan(second.len(), INPUTS);
    let reuse = reusable_prefix(&kept, &SCOPE, INSTANCE, &second, &cold);
    assert!(reuse > 0, "a 1500-token shared prefix must be reusable");
    assert!(reuse <= 1500, "never past the common prefix");
    assert!(
        cold.iter().any(|&(s, l)| s + l == reuse),
        "the reuse point is a cold-plan boundary"
    );
    // Every reused batch is exactly a cold batch.
    let reused: Vec<_> = kept.chunks.iter().take_while(|c| c.0 < reuse).collect();
    assert_eq!(
        reused.len(),
        cold.iter().take_while(|c| c.0 < reuse).count()
    );
    for (k, c) in reused.iter().zip(&cold) {
        assert_eq!(**k, *c);
    }
}

#[test]
fn identical_prompt_always_re_decodes_the_final_batch() {
    let prompt = tokens(900, 0);
    let kept = retained_after(&prompt, &[]);
    let cold = cold_plan(prompt.len(), INPUTS);
    let reuse = reusable_prefix(&kept, &SCOPE, INSTANCE, &prompt, &cold);
    let last = cold.last().unwrap();
    assert_eq!(reuse, last.0, "everything but the final batch is reused");
    assert!(reuse < prompt.len());
    // A one-batch prompt has nothing reusable.
    let short = tokens(40, 0);
    let kept = retained_after(&short, &[]);
    let cold = cold_plan(short.len(), INPUTS);
    assert_eq!(reusable_prefix(&kept, &SCOPE, INSTANCE, &short, &cold), 0);
}

#[test]
fn a_different_scope_or_instance_fully_resets() {
    let prompt = tokens(1200, 0);
    let kept = retained_after(&prompt, &[]);
    let cold = cold_plan(prompt.len(), INPUTS);
    assert!(reusable_prefix(&kept, &SCOPE, INSTANCE, &prompt, &cold) > 0);
    assert_eq!(reusable_prefix(&kept, &OTHER, INSTANCE, &prompt, &cold), 0);
    assert_eq!(
        reusable_prefix(&kept, &SCOPE, INSTANCE + 8, &prompt, &cold),
        0
    );
}

#[test]
fn divergence_inside_the_first_batch_fully_resets() {
    let first = tokens(1200, 0);
    let mut second = first.clone();
    second[3] ^= 0x55;
    let kept = retained_after(&first, &[]);
    let cold = cold_plan(second.len(), INPUTS);
    assert_eq!(reusable_prefix(&kept, &SCOPE, INSTANCE, &second, &cold), 0);
}

#[test]
fn generated_tokens_are_not_reused_as_multi_token_batches() {
    // Multi-turn: the next prompt contains the previous prompt and its
    // generated reply; the reply was decoded one token at a time.
    let first = tokens(1100, 0);
    let reply = tokens(120, 5);
    let kept = retained_after(&first, &reply);
    let mut second = first.clone();
    second.extend(&reply);
    second.extend(tokens(200, 6));
    let cold = cold_plan(second.len(), INPUTS);
    let reuse = reusable_prefix(&kept, &SCOPE, INSTANCE, &second, &cold);
    assert!(reuse <= first.len(), "single-token decodes never match");
}

#[test]
fn a_truncated_previous_prompt_only_matches_unclamped_batches() {
    // The previous prompt ended mid-schedule; its final batch was clamped by
    // the remaining length and differs from the longer prompt's batch there.
    let first = tokens(700, 0);
    let mut second = first.clone();
    second.extend(tokens(900, 1));
    let kept = retained_after(&first, &[]);
    let cold = cold_plan(second.len(), INPUTS);
    let reuse = reusable_prefix(&kept, &SCOPE, INSTANCE, &second, &cold);
    for (k, c) in kept.chunks.iter().zip(&cold) {
        if k.0 + k.1 <= reuse {
            assert_eq!(k, c);
        }
    }
    let first_cold = cold_plan(first.len(), INPUTS);
    let clamped = first_cold.last().unwrap();
    if !cold.contains(clamped) {
        assert!(reuse <= clamped.0, "a clamped final batch is never reused");
    }
}

#[test]
fn an_inconsistent_record_fully_resets() {
    let prompt = tokens(1200, 0);
    let mut kept = retained_after(&prompt, &[]);
    let cold = cold_plan(prompt.len(), INPUTS);
    kept.tokens.pop();
    assert!(!kept.is_consistent());
    assert_eq!(reusable_prefix(&kept, &SCOPE, INSTANCE, &prompt, &cold), 0);
    let mut gap = retained_after(&prompt, &[]);
    gap.chunks[0].1 -= 1;
    assert!(!gap.is_consistent());
    assert_eq!(reusable_prefix(&gap, &SCOPE, INSTANCE, &prompt, &cold), 0);
}
