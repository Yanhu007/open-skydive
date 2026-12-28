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
    /// Only runners that honor the per-request Copilot model may opt in.
    fn fast_watch_model(&self) -> Option<&str> {
        None
    }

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
    fast_watch: Option<Watch>,
}

#[derive(Debug, Clone)]
struct Watch {
    model: &'static str,
    client: CopilotResponsesClient,
}

impl CopilotTurnRunner {
    /// Wraps a [`CopilotResponsesClient`].
    pub fn new(client: CopilotResponsesClient) -> Self {
        let model = std::env::var_os("SKYDIVE_FAST_MODEL").and_then(|value| {
            let model = value.to_str().and_then(watch_model);
            if model.is_none() {
                tracing::warn!("unsupported SKYDIVE_FAST_MODEL; watch delegation disabled");
            }
            model
        });
        Self::with_watch(client, model)
    }

    fn with_watch(client: CopilotResponsesClient, model: Option<&'static str>) -> Self {
        let fast_watch = model.map(|model| Watch {
            model,
            client: client.with_independent_ws(),
        });
        Self { client, fast_watch }
    }
}

fn watch_model(value: &str) -> Option<&'static str> {
    match value.trim() {
        "gpt-6-sol" => Some("gpt-6-sol"),
        "gpt-5.4-nano" => Some("gpt-5.4-nano"),
        _ => None,
    }
}

#[test]
fn watch_routing_rejects_other_providers_and_unknown_models() {
    assert_eq!(watch_model(" gpt-6-sol "), Some("gpt-6-sol"));
    assert_eq!(watch_model("gpt-5.4-nano"), Some("gpt-5.4-nano"));
    for unsupported in ["", "gpt-6.1-terra", "other:gpt-6-sol", "gpt-6-sol-preview"] {
        assert!(watch_model(unsupported).is_none());
    }
}

impl TurnRunner for CopilotTurnRunner {
    fn fast_watch_model(&self) -> Option<&str> {
        self.fast_watch.as_ref().map(|watch| watch.model)
    }

    fn supports_review(&self) -> bool {
        true
    }

    fn stream_turn<'a>(
        &'a self,
        prefix: &'a ConversationPrefix,
        tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a> {
        Box::pin(async move {
            let (active, standby) = if tail.fast_watch {
                let watch = self
                    .fast_watch
                    .as_ref()
                    .filter(|w| tail.visual_control && w.model == prefix.model())
                    .ok_or_else(|| {
                        CopilotClientError::StreamError("unexpected watch model".into())
                    })?;
                // A cutoff on the preceding wait may have dropped the primary.
                (&watch.client, Some(&self.client))
            } else {
                (
                    &self.client,
                    self.fast_watch
                        .as_ref()
                        .filter(|_| tail.prewarm_watch)
                        .map(|w| &w.client),
                )
            };
            let turn = active.stream_turn(prefix, tail, tx);
            tokio::pin!(turn);
            if let Some(standby) = standby {
                // Only a handshake may overlap inference, never a second prompt.
                let warm = async {
                    if !standby.is_ws_warm().await && standby.prewarm_ws().await.is_err() {
                        tracing::debug!("standby prewarm unavailable; will connect on demand");
                    }
                };
                tokio::select! {
                    biased;
                    result = &mut turn => return result,
                    () = warm => {}
                }
            }
            turn.await
        })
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

#[cfg(test)]
async fn read_request_model(ws: &mut axum::extract::ws::WebSocket) -> String {
    let msg = ws.recv().await.unwrap().unwrap().into_text().unwrap();
    let body: serde_json::Value = serde_json::from_str(&msg).unwrap();
    body["model"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn cancelling_a_prewarmed_watch_preserves_the_primary_socket_and_auth_scope() {
    use std::sync::Arc;
    use std::time::Duration;

    use axum::extract::ws::{Message, WebSocketUpgrade};
    use axum::http::HeaderMap;
    use skydive_copilot::{
        COPILOT_VISION_HEADER, DEFAULT_COPILOT_MODEL, StaticTokenProvider, TokenProvider,
    };
    use skydive_proto::{ExecutionMode, HostAuthLease};

    let (accepted, mut sockets) = mpsc::unbounded_channel();
    let app = axum::Router::new().route(
        "/responses",
        axum::routing::get(
            move |upgrade: WebSocketUpgrade, headers: HeaderMap| async move {
                assert_eq!(headers[COPILOT_VISION_HEADER], "true");
                upgrade.on_upgrade(move |socket| async move {
                    assert!(accepted.send(socket).is_ok());
                })
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
        bearer_token: "test-lease".into(),
        endpoint: Some(format!("http://{}", listener.local_addr().unwrap())),
        expires_at_unix_ms: u64::MAX,
        profile_generation: 1,
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = CopilotResponsesClient::new(provider.clone()).unwrap();
    let runner = CopilotTurnRunner::with_watch(client, Some("gpt-6-sol"));
    let primary = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, "Wait", ExecutionMode::Act);
    let mut tail = TemporalVisionBundle {
        visual_control: true,
        curr_screen_webp: bytes::Bytes::from_static(b"frame"),
        ..Default::default()
    };
    let complete = Message::Text(r#"{"type":"response.completed"}"#.into());
    tokio::time::timeout(Duration::from_secs(3), async {
        runner.client.prewarm_ws().await.unwrap();
        let mut main = sockets.recv().await.unwrap();
        let observer = primary.for_fast_watch("gpt-6-sol");
        for cut_primary in [false, true] {
            tail.prewarm_watch = true;
            let (tx, _rx) = mpsc::channel(2);
            let mut watch = {
                let mut turn = runner.stream_turn(&primary, &tail, tx);
                let watch = tokio::select! {
                    result = &mut turn => panic!("primary stopped early: {result:?}"),
                    socket = async {
                        assert_eq!(read_request_model(&mut main).await, DEFAULT_COPILOT_MODEL);
                        let socket = sockets.recv().await.unwrap();
                        assert!(runner.fast_watch.as_ref().unwrap().client.is_ws_warm().await);
                        socket
                    } => socket,
                };
                if !cut_primary {
                    main.send(complete.clone()).await.unwrap();
                    turn.await.unwrap();
                }
                watch
            };
            assert_eq!(runner.client.is_ws_warm().await, !cut_primary);
            tail.prewarm_watch = false;
            tail.fast_watch = true;
            let (tx, _rx) = mpsc::channel(2);
            tokio::select! {
                result = runner.stream_turn(&observer, &tail, tx) => panic!("watch stopped early: {result:?}"),
                () = async {
                    assert_eq!(read_request_model(&mut watch).await, "gpt-6-sol");
                    if cut_primary {
                        main = sockets.recv().await.unwrap();
                        assert!(runner.client.is_ws_warm().await);
                    }
                } => {}
            }
            assert!(!runner.fast_watch.as_ref().unwrap().client.is_ws_warm().await);
            tail.fast_watch = false;
            let (tx, _rx) = mpsc::channel(2);
            let (result, ()) = tokio::join!(runner.stream_turn(&primary, &tail, tx), async {
                assert_eq!(read_request_model(&mut main).await, DEFAULT_COPILOT_MODEL);
                main.send(complete.clone()).await.unwrap();
            });
            result.unwrap();
            assert!(sockets.try_recv().is_err());
        }

        provider.revoke_generation(1);
        tail.fast_watch = true;
        let (tx, _rx) = mpsc::channel(2);
        assert!(matches!(
            runner.stream_turn(&observer, &tail, tx).await,
            Err(CopilotClientError::Auth(_))
        ));
    })
    .await
    .expect("prewarming must overlap the primary and never steal its connection");
    server.abort();
}
