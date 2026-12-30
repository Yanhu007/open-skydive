//! Pluggable upstream turn runner abstraction for `SessionActor`.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use skydive_copilot::{
    ConversationPrefix, CopilotClientError, CopilotResponsesClient, MultiProviderClient,
    ResponseUsage, StreamedTurnItem, TemporalVisionBundle,
};
use skydive_proto::CommandBody;
use tokio::sync::mpsc;

/// Boxed future returned by [`TurnRunner::stream_turn`].
pub type TurnFuture<'a> = Pin<Box<dyn Future<Output = Result<(), CopilotClientError>> + Send + 'a>>;

/// Executes one streaming `/responses` turn and pushes parsed commands into `tx`.
pub trait TurnRunner: Send + Sync + fmt::Debug {
    /// Whether the backend supports an independent, observation-only turn.
    fn supports_review(&self) -> bool {
        false
    }

    /// Streams commands for the current `prefix` and `tail` observation bundle.
    fn stream_turn<'a>(
        &'a self,
        prefix: &'a ConversationPrefix,
        tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a>;
}

/// Live GitHub Copilot HTTP/2 `/responses` turn runner.
#[derive(Debug, Clone)]
pub struct CopilotTurnRunner {
    client: CopilotResponsesClient,
}

impl CopilotTurnRunner {
    /// Wraps a [`CopilotResponsesClient`].
    pub const fn new(client: CopilotResponsesClient) -> Self {
        Self { client }
    }
}

impl TurnRunner for CopilotTurnRunner {
    fn supports_review(&self) -> bool {
        true
    }

    fn stream_turn<'a>(
        &'a self,
        prefix: &'a ConversationPrefix,
        tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a> {
        Box::pin(async move { self.client.stream_turn(prefix, tail, tx).await })
    }
}

/// Live multi-provider (`openai:`, `anthropic:`, `gemini:`, `qwen:`, `zhipu:`, `kimi:`,
/// `minimax:`, `deepseek:`, `ollama:`, etc.) streaming turn runner.
#[derive(Debug, Clone)]
pub struct MultiProviderTurnRunner {
    client: MultiProviderClient,
}

impl MultiProviderTurnRunner {
    /// Wraps a [`MultiProviderClient`].
    pub const fn new(client: MultiProviderClient) -> Self {
        Self { client }
    }
}

impl TurnRunner for MultiProviderTurnRunner {
    fn supports_review(&self) -> bool {
        true
    }

    fn stream_turn<'a>(
        &'a self,
        prefix: &'a ConversationPrefix,
        tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a> {
        Box::pin(async move { self.client.stream_turn(prefix, tail, tx).await })
    }
}

/// Deterministic scripted turn runner for offline unit tests and `skydive-lab` benchmarks.
#[derive(Debug, Default)]
pub struct ScriptedTurnRunner {
    turns: Mutex<Vec<Vec<CommandBody>>>,
}

impl ScriptedTurnRunner {
    /// Creates a scripted runner that replays `turns` in FIFO order.
    pub fn new(mut turns: Vec<Vec<CommandBody>>) -> Self {
        turns.reverse();
        Self {
            turns: Mutex::new(turns),
        }
    }
}

impl TurnRunner for ScriptedTurnRunner {
    fn stream_turn<'a>(
        &'a self,
        _prefix: &'a ConversationPrefix,
        _tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a> {
        let next_batch = self
            .turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop()
            .unwrap_or_default();
        Box::pin(async move {
            for cmd in next_batch {
                if tx.send(StreamedTurnItem::Command(cmd)).await.is_err() {
                    return Ok(());
                }
            }
            let _ = tx
                .send(StreamedTurnItem::Completed {
                    ttft_ms: 12,
                    usage: ResponseUsage {
                        input_tokens: 1000,
                        cached_input_tokens: 940,
                        output_tokens: 28,
                    },
                    stage_timings: skydive_proto::StageTimings {
                        send_to_first_token_ms: 12,
                        line_ready_ms: 12,
                        ..skydive_proto::StageTimings::default()
                    },
                })
                .await;
            Ok(())
        })
    }
}
