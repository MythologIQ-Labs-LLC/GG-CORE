//! Relay terminals: a clean completion carries the engine's usage as
//! additive optional fields that older clients ignore; cancel and deadline
//! terminals are unchanged.

use std::sync::Mutex;

use serde_json::Value;

use super::*;
use crate::engine::{FinishReason, StreamUsage};
use crate::ipc::protocol::{decode_message, encode_message};

#[derive(Default)]
struct Collect(Mutex<Vec<IpcMessage>>);

#[async_trait::async_trait]
impl StreamSender for Collect {
    async fn send(&self, message: IpcMessage) -> Result<(), HandlerError> {
        self.0.lock().unwrap().push(message);
        Ok(())
    }
}

impl Collect {
    fn chunks(&self) -> Vec<StreamChunk> {
        let frames = self.0.lock().unwrap();
        frames
            .iter()
            .map(|m| match m {
                IpcMessage::StreamChunk(c) => c.clone(),
                other => panic!("unexpected frame: {other:?}"),
            })
            .collect()
    }
}

fn terminal_of(frame: Frame) -> StreamChunk {
    match frame {
        Frame::Terminal(chunk) => chunk,
        Frame::Data(_) => panic!("expected the worker terminal, got data"),
        Frame::Abort(_) => panic!("expected the worker terminal, got an abort"),
    }
}

async fn relay(timeout: Duration, cancel: &CancellationToken, items: Vec<StreamItem>) -> Collect {
    let (tx, mut stream) = TokenStream::new(8, StreamBound::default());
    for item in items {
        match item {
            StreamItem::Token(t) => tx.token(t).await.unwrap(),
            StreamItem::Text(s) => tx.text(s).await.unwrap(),
            StreamItem::End(t) => tx.end(t).await.unwrap(),
        }
    }
    let out = Collect::default();
    relay_stream(RequestId(5), &mut stream, &out, cancel, timeout)
        .await
        .expect("relay");
    drop(tx);
    out
}

#[test]
fn clean_completion_maps_usage_into_the_final_frame() {
    let usage = StreamUsage::measured(17, 5, true);
    let end = Some(StreamItem::End(StreamTerminal::Complete(usage)));
    let chunk = terminal_of(frame_for(RequestId(5), end));
    assert!(chunk.is_final && chunk.error.is_none());
    assert_eq!(chunk.prompt_tokens, Some(17));
    assert_eq!(chunk.completion_tokens, Some(4));
    assert_eq!(chunk.finish_reason, Some(WireFinishReason::Stop));

    let length = StreamUsage::measured(9, 8, false);
    let end = Some(StreamItem::End(StreamTerminal::Complete(length)));
    let chunk = terminal_of(frame_for(RequestId(5), end));
    assert_eq!(chunk.finish_reason, Some(WireFinishReason::Length));
}

#[test]
fn unknown_usage_keeps_the_legacy_complete_frame() {
    let end = Some(StreamItem::End(StreamTerminal::Complete(
        StreamUsage::default(),
    )));
    let chunk = terminal_of(frame_for(RequestId(5), end));
    let wire = serde_json::to_value(&chunk).unwrap();
    for key in ["prompt_tokens", "completion_tokens", "finish_reason"] {
        assert!(
            wire.get(key).is_none(),
            "{key} must be omitted when unknown"
        );
    }
}

/// A new complete frame parses into a type that predates usage (older
/// clients ignore unknown keys) and round-trips through the codec.
#[test]
fn old_clients_still_parse_the_new_complete_frame() {
    #[derive(serde::Deserialize)]
    struct LegacyChunk {
        request_id: RequestId,
        token: u32,
        is_final: bool,
        error: Option<String>,
    }
    let usage = StreamUsage {
        prompt_tokens: Some(3),
        completion_tokens: Some(2),
        finish_reason: Some(FinishReason::MaxTokens),
    };
    let chunk = StreamChunk::complete(RequestId(8)).with_usage(&usage);
    let bytes = encode_message(&IpcMessage::StreamChunk(chunk.clone())).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["finish_reason"], Value::from("length"));
    let legacy: LegacyChunk = serde_json::from_value(wire).unwrap();
    assert_eq!(legacy.request_id, RequestId(8));
    assert_eq!(legacy.token, 0);
    assert!(legacy.is_final && legacy.error.is_none());
    match decode_message(&bytes).unwrap() {
        IpcMessage::StreamChunk(c) => {
            assert_eq!(c.prompt_tokens, Some(3));
            assert_eq!(c.completion_tokens, Some(2));
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

#[tokio::test]
async fn relay_writes_the_usage_terminal_after_data() {
    let usage = StreamUsage::measured(6, 2, true);
    let items = vec![
        StreamItem::Text("hi".into()),
        StreamItem::End(StreamTerminal::Complete(usage)),
    ];
    let out = relay(Duration::from_secs(5), &CancellationToken::new(), items).await;
    let chunks = out.chunks();
    assert_eq!(chunks.len(), 2);
    assert!(!chunks[0].is_final && chunks[0].finish_reason.is_none());
    let last = &chunks[1];
    assert!(last.is_final && last.error.is_none());
    assert_eq!(last.prompt_tokens, Some(6));
    assert_eq!(last.completion_tokens, Some(1));
    assert_eq!(last.finish_reason, Some(WireFinishReason::Stop));
}

#[tokio::test]
async fn cancelled_terminal_is_unchanged() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let out = relay(Duration::from_secs(5), &cancel, Vec::new()).await;
    let chunks = out.chunks();
    assert_eq!(chunks.len(), 1);
    let c = &chunks[0];
    assert!(c.is_final);
    assert_eq!(c.error.as_deref(), Some("cancelled"));
    assert_eq!(c.finish_reason, Some(WireFinishReason::Cancelled));
    assert!(c.prompt_tokens.is_none() && c.completion_tokens.is_none());
}

#[tokio::test]
async fn deadline_terminal_is_unchanged() {
    let cancel = CancellationToken::new();
    let out = relay(Duration::from_millis(20), &cancel, Vec::new()).await;
    let chunks = out.chunks();
    assert_eq!(chunks.len(), 1);
    let c = &chunks[0];
    assert!(c.is_final);
    assert_eq!(c.error.as_deref(), Some("stream deadline exceeded"));
    assert_eq!(c.finish_reason, Some(WireFinishReason::Deadline));
    assert!(c.prompt_tokens.is_none() && c.completion_tokens.is_none());
    assert!(cancel.is_cancelled(), "the deadline also stops the worker");
}

#[test]
fn error_terminal_carries_no_usage() {
    let end = Some(StreamItem::End(StreamTerminal::Error("boom".into())));
    let chunk = terminal_of(frame_for(RequestId(5), end));
    assert_eq!(chunk.error.as_deref(), Some("boom"));
    assert_eq!(chunk.finish_reason, Some(WireFinishReason::Error));
    assert!(chunk.completion_tokens.is_none());
}
