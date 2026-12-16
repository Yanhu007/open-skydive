//! Warm HTTP/2 GitHub Copilot `/responses` streaming client.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use skydive_proto::{CommandBody, DslLineStream, DslParseError};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::auth::{AuthError, TokenProvider};
use crate::kv_cache::{ConversationPrefix, TemporalVisionBundle};
use crate::sse::{ResponseUsage, SseEventParser, SseResponseEvent};

/// Required GitHub Copilot header whenever `/responses` payloads include `input_image` items.
pub const COPILOT_VISION_HEADER: &str = "Copilot-Vision-Request";

/// Errors returned by [`CopilotResponsesClient`].
#[derive(Debug, Error)]
pub enum CopilotClientError {
    /// Failed to acquire or validate a Copilot bearer token.
    #[error("authentication error: {0}")]
    Auth(#[from] AuthError),
    /// HTTP/2 transport error.
    #[error("HTTP request error: {0}")]
    Http(#[from] reqwest::Error),
    /// Non-success HTTP status returned by `/responses`.
    #[error("Copilot API returned HTTP {status}: {body}")]
    ApiStatus {
        /// HTTP status code.
        status: u16,
        /// Bounded response error body.
        body: String,
    },
    /// Upstream SSE emitted an explicit error event.
    #[error("upstream stream error: {0}")]
    StreamError(String),
}

/// Items emitted by a streaming `/responses` turn.
#[derive(Debug, Clone)]
pub enum StreamedTurnItem {
    /// A single parsed DSL command ready for immediate Guardian Tier-1 check and client dispatch.
    Command(CommandBody),
    /// A line that failed DSL parsing (logged / escalated without crashing the stream).
    ParseError(DslParseError),
    /// Final turn metrics emitted when `response.completed` arrives.
    Completed {
        /// Time to first token / first delta in milliseconds.
        ttft_ms: u64,
        /// Token and KV-cache usage.
        usage: ResponseUsage,
    },
}

/// Warm HTTP/2 client for GitHub Copilot `POST /responses`.
#[derive(Debug, Clone)]
pub struct CopilotResponsesClient {
    http: reqwest::Client,
    token_provider: Arc<dyn TokenProvider>,
}

impl CopilotResponsesClient {
    /// Constructs a warm HTTP/2 client backed by `token_provider`.
    pub fn new(token_provider: Arc<dyn TokenProvider>) -> Result<Self, CopilotClientError> {
        let http = reqwest::Client::builder()
            .http2_adaptive_window(true)
            .http2_keep_alive_interval(Duration::from_secs(20))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()?;
        Ok(Self {
            http,
            token_provider,
        })
    }

    /// Streams one `/responses` turn, parsing each `\n`-terminated DSL line immediately into `tx`.
    ///
    /// Performs a single retry on transient HTTP/2 errors ONLY if no command has been emitted yet.
    pub async fn stream_turn(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> Result<(), CopilotClientError> {
        let (payload, has_vision) = prefix.build_responses_payload(tail);
        let mut emitted_any = false;

        for attempt in 0..2 {
            match self
                .stream_once(&payload, has_vision, &tx, &mut emitted_any)
                .await
            {
                Ok(()) => return Ok(()),
                Err(err) if attempt == 0 && !emitted_any && is_retryable(&err) => {
                    tracing::warn!(error = %err, "transient HTTP/2 error before first command; retrying once");
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    async fn stream_once(
        &self,
        payload: &serde_json::Value,
        has_vision: bool,
        tx: &mpsc::Sender<StreamedTurnItem>,
        emitted_any: &mut bool,
    ) -> Result<(), CopilotClientError> {
        let auth = self.token_provider.acquire_for_request().await?;
        let url = format!("{}/responses", auth.endpoint().trim_end_matches('/'));

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            HeaderName::from_static("editor-version"),
            HeaderValue::from_static("vscode/1.100.0"),
        );
        headers.insert(
            HeaderName::from_static("editor-plugin-version"),
            HeaderValue::from_static("open-skydive/0.1.0"),
        );
        headers.insert(
            HeaderName::from_static("copilot-integration-id"),
            HeaderValue::from_static("vscode-chat"),
        );
        let bearer = format!("Bearer {}", auth.bearer_secret());
        if let Ok(val) = HeaderValue::from_str(&bearer) {
            headers.insert(AUTHORIZATION, val);
        }
        if has_vision {
            headers.insert(
                HeaderName::from_static("copilot-vision-request"),
                HeaderValue::from_static("true"),
            );
        }

        let started = Instant::now();
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(payload)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(CopilotClientError::ApiStatus { status, body });
        }

        let mut sse = SseEventParser::new();
        let mut dsl = DslLineStream::new();
        let mut ttft_ms: Option<u64> = None;
        let mut usage = ResponseUsage::default();
        let mut byte_stream = resp.bytes_stream();

        while let Some(chunk_res) = byte_stream.next().await {
            let chunk = chunk_res?;
            let text = String::from_utf8_lossy(&chunk);
            for ev in sse.push_chunk(&text) {
                match ev {
                    SseResponseEvent::TextDelta(delta) => {
                        if ttft_ms.is_none() {
                            ttft_ms = Some(
                                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                            );
                        }
                        for parsed in dsl.push_chunk(&delta) {
                            *emitted_any = true;
                            let item = match parsed {
                                Ok(cmd) => StreamedTurnItem::Command(cmd),
                                Err(e) => StreamedTurnItem::ParseError(e),
                            };
                            if tx.send(item).await.is_err() {
                                return Ok(());
                            }
                        }
                    }
                    SseResponseEvent::Completed(u) => {
                        usage = u;
                    }
                    SseResponseEvent::Error(msg) => {
                        return Err(CopilotClientError::StreamError(msg));
                    }
                }
            }
        }

        if let Some(tail_cmd) = dsl.finish() {
            *emitted_any = true;
            let item = match tail_cmd {
                Ok(cmd) => StreamedTurnItem::Command(cmd),
                Err(e) => StreamedTurnItem::ParseError(e),
            };
            let _ = tx.send(item).await;
        }

        let _ = tx
            .send(StreamedTurnItem::Completed {
                ttft_ms: ttft_ms.unwrap_or(0),
                usage,
            })
            .await;

        Ok(())
    }
}

fn is_retryable(err: &CopilotClientError) -> bool {
    matches!(err, CopilotClientError::Http(_))
        || matches!(err, CopilotClientError::ApiStatus { status, .. } if *status >= 500)
}
