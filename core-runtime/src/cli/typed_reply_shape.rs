//! Expected typed result shape, bound to the request before it is sent.
//!
//! A request whose shape the daemon must refuse is refused here with the
//! daemon's own specific reason (one wording, `engine::validate_batch_len`),
//! never with a generic shape error and never by sending it.

use super::CliError;
use crate::engine::output::{valid_classification, valid_embedding};
use crate::ipc::protocol_typed::{TypedInferenceRequest, TypedInput, TypedResult, TypedTask};

/// Capture the expected result shape before moving the request onto the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReplyShape {
    Embedding,
    Batch(usize),
    Classification,
}

impl ReplyShape {
    pub(super) fn from_request(request: &TypedInferenceRequest) -> Result<Self, CliError> {
        match (&request.task, &request.input) {
            (TypedTask::Embedding, TypedInput::Single(_)) => Ok(Self::Embedding),
            (TypedTask::Embedding, TypedInput::Batch(items)) => {
                crate::engine::validate_batch_len(items.len())
                    .map_err(|e| CliError::Protocol(e.to_string()))?;
                Ok(Self::Batch(items.len()))
            }
            (TypedTask::TextClassification, TypedInput::Single(_)) => Ok(Self::Classification),
            _ => Err(CliError::Protocol(
                "unsupported typed task/input shape".into(),
            )),
        }
    }

    pub(super) fn validate(self, result: &TypedResult) -> Result<(), CliError> {
        let valid = match (self, result) {
            (Self::Embedding, TypedResult::Embedding(item)) => {
                valid_embedding(&item.vector, item.dimensions)
            }
            (Self::Batch(count), TypedResult::EmbeddingBatch { items }) => {
                valid_batch(count, items)
            }
            (
                Self::Classification,
                TypedResult::Classification {
                    label,
                    confidence,
                    all_labels,
                },
            ) => valid_classification(
                label,
                *confidence,
                all_labels
                    .iter()
                    .map(|item| (item.label.as_str(), item.confidence)),
            ),
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(CliError::Protocol(
                "typed result violates requested task or shape".into(),
            ))
        }
    }
}

fn valid_batch(count: usize, items: &[crate::ipc::protocol_typed::Embedding]) -> bool {
    items.len() == count
        && items.first().is_some_and(|first| {
            items.iter().all(|item| {
                item.dimensions == first.dimensions
                    && valid_embedding(&item.vector, item.dimensions)
            })
        })
}

#[cfg(test)]
#[path = "typed_reply_shape_tests.rs"]
mod tests;
