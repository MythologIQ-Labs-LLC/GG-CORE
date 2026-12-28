//! Inference output types for CORE Runtime.
//!
//! Each output variant maps to a specific inference capability.

use std::collections::BTreeSet;

const MAX_EMBEDDING_DIM: usize = 16_384;
const MAX_CLASS_LABELS: usize = 2_048;
const MAX_CLASS_LABEL_BYTES: usize = 256;

pub(crate) fn valid_embedding(vector: &[f32], dimensions: usize) -> bool {
    (1..=MAX_EMBEDDING_DIM).contains(&dimensions)
        && vector.len() == dimensions
        && vector.iter().all(|value| value.is_finite())
}

/// The label-only part of the typed classification contract. Load planning
/// can refuse metadata that could never produce a valid classification.
pub(crate) fn valid_classification_labels(labels: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    valid_label_count(labels.len())
        && labels
            .iter()
            .all(|label| insert_valid_label(&mut seen, label))
}

fn valid_label_count(count: usize) -> bool {
    (1..=MAX_CLASS_LABELS).contains(&count)
}

fn insert_valid_label<'a>(seen: &mut BTreeSet<&'a str>, label: &'a str) -> bool {
    valid_label(label) && seen.insert(label)
}

/// Shared producer/consumer invariant: unique bounded labels, valid scores,
/// and a predicted label with the maximum score. Ties are permitted.
pub(crate) fn valid_classification<'a>(
    label: &str,
    confidence: f32,
    scores: impl ExactSizeIterator<Item = (&'a str, f32)>,
) -> bool {
    if !valid_label_count(scores.len()) || !valid_label(label) || !valid_score(confidence) {
        return false;
    }
    let mut seen = BTreeSet::new();
    let mut top_found = false;
    for (candidate, score) in scores {
        if !valid_score(score) || score > confidence || !insert_valid_label(&mut seen, candidate) {
            return false;
        }
        if candidate == label {
            top_found = score == confidence;
        }
    }
    top_found
}

fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_CLASS_LABEL_BYTES
}

fn valid_score(score: f32) -> bool {
    score.is_finite() && (0.0..=1.0).contains(&score)
}

impl ClassificationResult {
    pub(crate) fn has_valid_scores(&self) -> bool {
        valid_classification(
            &self.label,
            self.confidence,
            self.all_labels
                .iter()
                .map(|(label, score)| (label.as_str(), *score)),
        )
    }
}

/// Output variants for inference operations.
#[derive(Debug, Clone)]
pub enum InferenceOutput {
    Classification(ClassificationResult),
    Generation(GenerationResult),
    Embedding(EmbeddingResult),
    /// One embedding per input of a `TextBatch`, in input order.
    EmbeddingBatch(Vec<EmbeddingResult>),
    Entities(Vec<EntityResult>),
}

/// Result of text classification inference.
#[derive(Debug, Clone)]
pub struct ClassificationResult {
    /// Predicted label (highest confidence).
    pub label: String,
    /// Confidence score for predicted label (0.0–1.0).
    pub confidence: f32,
    /// All labels with their confidence scores, sorted by confidence descending.
    pub all_labels: Vec<(String, f32)>,
}

/// Result of text generation inference.
#[derive(Debug, Clone)]
pub struct GenerationResult {
    /// Generated text output.
    pub text: String,
    /// Number of tokens generated.
    pub tokens_generated: u32,
    /// Reason generation stopped.
    pub finish_reason: FinishReason,
    /// Tokenized prompt length, when the backend measured it (GGUF unary
    /// generation). `None` when the backend does not report it.
    pub prompt_tokens: Option<u32>,
}

/// Result of embedding generation.
#[derive(Debug, Clone)]
pub struct EmbeddingResult {
    /// The embedding vector.
    pub vector: Vec<f32>,
    /// Dimensionality of the embedding.
    pub dimensions: usize,
}

/// Result of named entity recognition.
#[derive(Debug, Clone)]
pub struct EntityResult {
    /// Extracted entity text.
    pub text: String,
    /// Entity label/type (e.g., "PERSON", "ORG", "DATE").
    pub label: String,
    /// Start byte offset in source text.
    pub start: usize,
    /// End byte offset in source text.
    pub end: usize,
    /// Confidence score (0.0–1.0).
    pub confidence: f32,
}

/// Reason why text generation finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinishReason {
    /// Model emitted stop token naturally.
    Stop,
    /// Hit max_tokens limit.
    MaxTokens,
    /// Hit timeout_ms limit.
    Timeout,
    /// Content filter triggered.
    ContentFiltered,
    /// Request was cancelled by caller.
    Cancelled,
}

impl InferenceOutput {
    /// Returns true if this is a classification result.
    pub fn is_classification(&self) -> bool {
        matches!(self, Self::Classification(_))
    }

    /// Returns true if this is a generation result.
    pub fn is_generation(&self) -> bool {
        matches!(self, Self::Generation(_))
    }

    /// Returns true if this is an embedding result.
    pub fn is_embedding(&self) -> bool {
        matches!(self, Self::Embedding(_))
    }

    /// Returns true if this is a batch-embedding result.
    pub fn is_embedding_batch(&self) -> bool {
        matches!(self, Self::EmbeddingBatch(_))
    }
}
