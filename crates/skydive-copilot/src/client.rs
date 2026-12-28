//! Warm HTTP/2 GitHub Copilot `/responses` streaming client.

mod timing;

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt as _, StreamExt as _};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use skydive_proto::{CommandBody, DslLineStream, DslParseError, StageTimings};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::auth::{AuthError, CopilotAuthToken, TokenProvider};
use crate::kv_cache::{ConversationPrefix, TemporalVisionBundle};
use crate::sse::{ResponseUsage, SseEventParser, SseResponseEvent};
pub use timing::{
    AttemptTiming, InputTiming, InputTimingObserver, InputTransport, RequestEnd, RequestTiming,
    RequestTimingObserver,
};
use timing::{Probe, SendTiming, record_lines};

/// Required GitHub Copilot header whenever `/responses` payloads include `input_image` items.
pub const COPILOT_VISION_HEADER: &str = "Copilot-Vision-Request";

/// Idle threshold (seconds) before [`CopilotResponsesClient::keepalive_ping`] sends a WS `Ping`.
pub const WS_IDLE_KEEPALIVE_SECS: u64 = 25;

/// Maximum age (seconds) for an idle pooled `ws:/responses` connection before proactive recycle.
pub const WS_MAX_IDLE_SECS: u64 = 240;

/// Transport that delivered a logical turn, after any pre-command fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseTransport {
    WebSocket,
    Sse,
}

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
    /// The provider sent `error` or `response.failed`, not a transport failure.
    #[error("upstream error event on the {0:?} response stream")]
    Upstream(ResponseTransport),
    /// The consumer left before the response could be delivered. Never retry.
    #[error("response receiver closed")]
    ReceiverClosed,
    /// The response stream could not be established or ended unexpectedly.
    #[error("upstream stream error: {0}")]
    StreamError(String),
}

/// Items emitted by a streaming `/responses` turn.
#[derive(Debug, Clone)]
pub enum StreamedTurnItem {
    /// Bounded, non-executable observation of remaining work.
    Progress(crate::progress::Checkpoint),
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
        /// Upstream transport & streaming stage timings (`transport_connect_ms`, `send_to_first_token_ms`,
        /// `between_tokens_ms`, `line_ready_ms`).
        stage_timings: StageTimings,
    },
}

pub(crate) fn parse_turn_line(line: &str) -> Option<StreamedTurnItem> {
    if let Some(json) = line.trim().strip_prefix("#progress ") {
        if let Some(state) = crate::progress::Checkpoint::parse(json) {
            return Some(StreamedTurnItem::Progress(state));
        }
        tracing::warn!("Ignoring invalid progress checkpoint");
        return None;
    }
    match skydive_proto::parse_dsl_line(line) {
        Ok(cmd) => cmd.map(StreamedTurnItem::Command),
        Err(err) => Some(StreamedTurnItem::ParseError(err)),
    }
}

struct PersistentWs {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    endpoint: String,
    profile_generation: u64,
    vision: bool,
    last_activity: Instant,
    responses: u32,
}

impl PersistentWs {
    fn reusable(&self, auth: &CopilotAuthToken, has_vision: bool) -> bool {
        self.endpoint == auth.endpoint()
            && self.profile_generation == auth.profile_generation()
            && (!has_vision || self.vision)
            && self.last_activity.elapsed() < Duration::from_secs(WS_MAX_IDLE_SECS)
    }
}

/// Warm HTTP/2 + persistent WebSocket (`ws:/responses`) client for GitHub Copilot `/responses`.
#[derive(Clone)]
pub struct CopilotResponsesClient {
    http: reqwest::Client,
    token_provider: Arc<dyn TokenProvider>,
    ws: Arc<Mutex<Option<PersistentWs>>>,
    prefer_ws: bool,
    input_observer: Option<InputTimingObserver>,
    request_observer: Option<RequestTimingObserver>,
}

impl std::fmt::Debug for CopilotResponsesClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CopilotResponsesClient")
            .field("prefer_ws", &self.prefer_ws)
            .finish_non_exhaustive()
    }
}

impl CopilotResponsesClient {
    /// Constructs a warm HTTP/2 + persistent `ws:/responses` client backed by `token_provider`.
    pub fn new(token_provider: Arc<dyn TokenProvider>) -> Result<Self, CopilotClientError> {
        let http = reqwest::Client::builder()
            .http2_adaptive_window(true)
            .http2_keep_alive_interval(Duration::from_secs(20))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()?;
        let prefer_ws =
            std::env::var("SKYDIVE_TRANSPORT").map_or(true, |v| !v.eq_ignore_ascii_case("http"));
        Ok(Self {
            http,
            token_provider,
            ws: Arc::new(Mutex::new(None)),
            prefer_ws,
            input_observer: None,
            request_observer: None,
        })
    }

    /// Observe the first parsed mutation before enqueueing it, even if the
    /// stream is later interrupted. The observer must not block.
    #[must_use]
    pub fn with_input_observer(mut self, observer: InputTimingObserver) -> Self {
        self.input_observer = Some(observer);
        self
    }

    /// Observe call boundaries, including cancellation. The callback runs on
    /// drop and must neither block nor panic. No payload or credential is retained.
    #[must_use]
    pub fn with_request_observer(mut self, observer: RequestTimingObserver) -> Self {
        self.request_observer = Some(observer);
        self
    }

    /// Share request-scoped auth and the HTTP pool, but not a socket whose
    /// unfinished response must be discarded when a watch is cancelled.
    #[must_use]
    pub fn with_independent_ws(&self) -> Self {
        Self {
            ws: Arc::new(Mutex::new(None)),
            ..self.clone()
        }
    }

    /// Returns `true` when a warm persistent `ws:/responses` socket is currently pooled.
    pub async fn is_ws_warm(&self) -> bool {
        self.ws.lock().await.is_some()
    }

    /// Eagerly pre-warms the persistent `ws:/responses` connection ahead of Turn 0 so the first
    /// user request avoids cold TLS/WebSocket handshake latency.
    ///
    /// Returns `Ok(true)` if a connection is now warm, or `Ok(false)` when WS transport is disabled.
    pub async fn prewarm_ws(&self) -> Result<bool, CopilotClientError> {
        if !self.prefer_ws {
            return Ok(false);
        }
        let auth = self.token_provider.acquire_for_request().await?;
        let mut guard = self.ws.lock().await;
        let reusable = guard.as_ref().is_some_and(|c| c.reusable(&auth, true));
        if !reusable {
            *guard = Some(Self::connect_ws(&auth, true).await?);
        }
        Ok(true)
    }

    /// Keep at most one handshake in flight per listener. The caller owns a dedicated
    /// set for its lifetime; this never receives a transcript or sends a prompt.
    pub fn prewarm_on_speech(&self, pending: &mut JoinSet<()>) -> bool {
        if let Some(Err(_)) = pending.try_join_next() {
            tracing::warn!("Speech prewarm worker stopped unexpectedly");
        }
        if !self.prefer_ws || !pending.is_empty() {
            return false;
        }
        let client = self.clone();
        pending.spawn(async move {
            if client.prewarm_ws().await.is_err() {
                tracing::warn!("Speech prewarm unavailable; normal request transport will retry");
            }
        });
        true
    }

    /// Sends a lightweight WebSocket `Ping` keepalive on an idle pooled `ws:/responses` socket,
    /// proactively evicting expired or broken sockets before the next turn hits a dead peer.
    ///
    /// Returns `Ok(true)` if a ping was sent successfully, `Ok(false)` if no warm socket was idle.
    pub async fn keepalive_ping(&self) -> Result<bool, CopilotClientError> {
        if !self.prefer_ws {
            return Ok(false);
        }
        let mut guard = self.ws.lock().await;
        let Some(conn) = guard.as_mut() else {
            return Ok(false);
        };
        if conn.last_activity.elapsed() >= Duration::from_secs(WS_MAX_IDLE_SECS) {
            *guard = None;
            return Ok(false);
        }
        if conn.last_activity.elapsed() < Duration::from_secs(WS_IDLE_KEEPALIVE_SECS) {
            return Ok(false);
        }
        match conn
            .stream
            .send(WsMessage::Ping(bytes::Bytes::from_static(b"skydive")))
            .await
        {
            Ok(()) => {
                conn.last_activity = Instant::now();
                Ok(true)
            }
            Err(err) => {
                *guard = None;
                Err(CopilotClientError::StreamError(format!(
                    "ws keepalive ping failed: {err}"
                )))
            }
        }
    }

    /// Spawns a background task that pre-warms `ws:/responses` and periodically sends idle
    /// keepalive `Ping` probes for long-lived pooled hosts (`skydive-mcp` / `skydive-server`).
    pub fn spawn_ws_keepalive(&self) -> Option<tokio::task::JoinHandle<()>> {
        if !self.prefer_ws {
            return None;
        }
        let client = self.clone();
        Some(tokio::spawn(async move {
            if client.prewarm_ws().await.is_err() {
                tracing::debug!("Copilot prewarm unavailable; will connect on demand");
            }
            let mut interval = tokio::time::interval(Duration::from_secs(WS_IDLE_KEEPALIVE_SECS));
            interval.tick().await;
            loop {
                interval.tick().await;
                if let Err(err) = client.keepalive_ping().await {
                    tracing::debug!(error = %err, "ws keepalive recycled stale connection");
                    if client.prewarm_ws().await.is_err() {
                        tracing::debug!("Copilot prewarm unavailable after keepalive");
                    }
                }
            }
        }))
    }

    /// Streams one `/responses` turn, parsing each `\n`-terminated DSL line immediately into `tx`.
    ///
    /// Uses a persistent `wss://.../responses` connection when enabled, retrying once on a fresh
    /// WS socket if a pooled connection expired before the first command, then transparently
    /// falling back to warm HTTP/2 POST SSE if WS still fails before any command is emitted.
    pub async fn stream_turn(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> Result<(), CopilotClientError> {
        self.stream_turn_with_transport(prefix, tail, tx)
            .await
            .map(|_| ())
    }

    /// As [`Self::stream_turn`], with the observed transport for evaluator accounting.
    pub async fn stream_turn_with_transport(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> Result<ResponseTransport, CopilotClientError> {
        let mut probe = Probe::new(self, tail.capture_ntp_ms);
        // A silent upstream cannot notice a failed channel send. Drop the
        // in-flight socket (and its pool guard) as soon as the receiver leaves.
        let result = tokio::select! {
            biased;
            () = tx.closed() => Err(CopilotClientError::ReceiverClosed),
            response = self.stream_request(prefix, tail, &tx, probe.as_mut()) => response,
        };
        if let Some(timing) = &mut probe {
            timing.end = match &result {
                Ok(_) => RequestEnd::Response,
                Err(CopilotClientError::ReceiverClosed) => RequestEnd::ReceiverClosed,
                Err(_) => RequestEnd::Error,
            };
        }
        result
    }

    async fn stream_request(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: &mpsc::Sender<StreamedTurnItem>,
        mut probe: Option<&mut Probe<'_>>,
    ) -> Result<ResponseTransport, CopilotClientError> {
        let (mut payload, has_vision) = prefix.build_responses_payload(tail);
        let mut emitted_any = false;

        if self.prefer_ws {
            let create = ws_create_message(&mut payload)?;
            if let Some(probe) = &mut probe {
                probe.checking_pool();
            }
            let had_warm = self.ws.lock().await.is_some();
            for ws_attempt in 0..=usize::from(had_warm) {
                match self
                    .stream_via_ws(
                        &create,
                        has_vision,
                        tx,
                        &mut emitted_any,
                        probe.as_deref_mut(),
                    )
                    .await
                {
                    Ok(()) => return Ok(ResponseTransport::WebSocket),
                    Err(CopilotClientError::ReceiverClosed) => {
                        return Err(CopilotClientError::ReceiverClosed);
                    }
                    Err(err) if !emitted_any && ws_attempt == 0 && had_warm => {
                        tracing::debug!(error = %err, "pooled ws:/responses expired; retrying once with fresh socket");
                    }
                    Err(err) if !emitted_any => {
                        tracing::warn!(error = %err, "ws:/responses failed before first command; falling back to HTTP/2 SSE");
                        break;
                    }
                    Err(err) => return Err(err),
                }
            }
        }

        for attempt in 0..2 {
            match self
                .stream_once(
                    &payload,
                    has_vision,
                    tx,
                    &mut emitted_any,
                    probe.as_deref_mut(),
                )
                .await
            {
                Ok(()) => break,
                Err(err) if attempt == 0 && !emitted_any && is_retryable(&err) => {
                    tracing::warn!(error = %err, "transient HTTP/2 error before first command; retrying once");
                }
                Err(err) => return Err(err),
            }
        }
        Ok(ResponseTransport::Sse)
    }

    async fn connect_ws(
        auth: &CopilotAuthToken,
        has_vision: bool,
    ) -> Result<PersistentWs, CopilotClientError> {
        let base = auth.endpoint().trim_end_matches('/');
        let ws_base = if let Some(rest) = base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            base.to_owned()
        };
        let url = format!("{ws_base}/responses");
        let mut req = url
            .into_client_request()
            .map_err(|e| CopilotClientError::StreamError(format!("invalid ws url: {e}")))?;
        let headers = req.headers_mut();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", auth.bearer_secret()))
                .map_err(|e| CopilotClientError::StreamError(e.to_string()))?,
        );
        headers.insert(
            HeaderName::from_static("editor-version"),
            HeaderValue::from_static("vscode/1.100.0"),
        );
        headers.insert(
            HeaderName::from_static("copilot-integration-id"),
            HeaderValue::from_static("vscode-chat"),
        );
        if has_vision {
            headers.insert(
                HeaderName::from_static("copilot-vision-request"),
                HeaderValue::from_static("true"),
            );
        }

        let (stream, _resp) = tokio::time::timeout(
            Duration::from_secs(30),
            connect_async_with_config(req, None, true),
        )
        .await
        .map_err(|_| CopilotClientError::StreamError("ws connect timed out after 30s".to_owned()))?
        .map_err(|e| CopilotClientError::StreamError(format!("ws connect failed: {e}")))?;
        Ok(PersistentWs {
            stream,
            endpoint: auth.endpoint().to_owned(),
            profile_generation: auth.profile_generation(),
            vision: has_vision,
            last_activity: Instant::now(),
            responses: 0,
        })
    }

    #[allow(clippy::too_many_lines)]
    async fn stream_via_ws(
        &self,
        create: &WsMessage,
        has_vision: bool,
        tx: &mpsc::Sender<StreamedTurnItem>,
        emitted_any: &mut bool,
        probe: Option<&mut Probe<'_>>,
    ) -> Result<(), CopilotClientError> {
        let mut timing = probe.map(Probe::attempt);
        let auth = self.token_provider.acquire_for_request().await?;
        let authorized = Instant::now();
        if let Some(timing) = &mut timing {
            timing.authorized(authorized);
        }
        let mut guard = self.ws.lock().await;
        let need_reconnect = guard
            .as_ref()
            .is_none_or(|c| !c.reusable(&auth, has_vision));
        let connect_start = Instant::now();
        let transport = if need_reconnect {
            InputTransport::NewWs
        } else {
            InputTransport::ReusedWs
        };
        let transport_connect_ms = if need_reconnect {
            if let Some(timing) = &mut timing {
                timing.connecting(connect_start);
            }
            *guard = Some(Self::connect_ws(&auth, has_vision).await?);
            u32::try_from(connect_start.elapsed().as_millis()).unwrap_or(u32::MAX)
        } else {
            0
        };

        let started = Instant::now();
        // A dropped turn must drop its socket too. Only pool it again after the response
        // boundary, or a late delta could become the first command of the next turn.
        let mut conn = guard.take().expect("ws connection initialized");
        let prior_ws_responses = Some(conn.responses);
        if let Some(timing) = &mut timing {
            timing.sending(transport, prior_ws_responses, started);
        }
        match tokio::time::timeout(Duration::from_secs(30), conn.stream.send(create.clone())).await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                return Err(CopilotClientError::StreamError(format!(
                    "ws send failed: {err}"
                )));
            }
            Err(_) => {
                return Err(CopilotClientError::StreamError(
                    "ws send timed out after 30s".to_owned(),
                ));
            }
        }
        conn.last_activity = Instant::now();
        if let Some(timing) = &mut timing {
            timing.sent(conn.last_activity);
        }
        let send = SendTiming {
            transport,
            prior_ws_responses,
            authorized,
            sending: started,
            sent: conn.last_activity,
        };

        let mut dsl = DslLineStream::new();
        let mut ttft_ms: Option<u64> = None;
        let mut first_token_at: Option<Instant> = None;
        let mut first_line_ms: Option<u32> = None;
        let mut usage = ResponseUsage::default();
        let mut completed = false;
        let turn_deadline = tokio::time::Instant::now() + Duration::from_secs(120);

        loop {
            let next_frame = match tokio::time::timeout_at(turn_deadline, conn.stream.next()).await
            {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(_) => {
                    return Err(CopilotClientError::StreamError(
                        "ws turn timed out after 120s".to_owned(),
                    ));
                }
            };
            let msg = match next_frame {
                Ok(m) => m,
                Err(err) => {
                    return Err(CopilotClientError::StreamError(format!(
                        "ws recv failed: {err}"
                    )));
                }
            };
            conn.last_activity = Instant::now();
            match msg {
                WsMessage::Text(txt) => {
                    if let Some(timing) = &mut timing {
                        timing.response();
                    }
                    let Ok(val) = serde_json::from_str::<serde_json::Value>(txt.as_str()) else {
                        continue;
                    };
                    let ev_type = val
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    match ev_type {
                        "response.output_text.delta" => {
                            if let Some(delta) =
                                val.get("delta").and_then(serde_json::Value::as_str)
                            {
                                if ttft_ms.is_none() {
                                    ttft_ms = Some(
                                        u64::try_from(started.elapsed().as_millis())
                                            .unwrap_or(u64::MAX),
                                    );
                                    first_token_at = Some(Instant::now());
                                }
                                if let Some(timing) = &mut timing {
                                    timing.text(delta);
                                }
                                let lines = dsl.push_lines(delta, parse_turn_line);
                                record_lines(&mut timing, &lines, &send, None);
                                for item in lines {
                                    if !matches!(item, StreamedTurnItem::Progress(_)) {
                                        first_line_ms.get_or_insert_with(|| {
                                            u32::try_from(started.elapsed().as_millis())
                                                .unwrap_or(u32::MAX)
                                        });
                                        *emitted_any = true;
                                    }
                                    tx.send(item)
                                        .await
                                        .map_err(|_| CopilotClientError::ReceiverClosed)?;
                                }
                            }
                        }
                        "response.completed"
                        | "response.done"
                        | "response.incomplete"
                        | "response.cancelled" => {
                            if let Some(u) = val
                                .get("response")
                                .and_then(|r| r.get("usage"))
                                .or_else(|| val.get("usage"))
                            {
                                usage.input_tokens = u
                                    .get("input_tokens")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(0);
                                usage.cached_input_tokens = u
                                    .get("input_tokens_details")
                                    .and_then(|d| d.get("cached_tokens"))
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(0);
                                usage.output_tokens = u
                                    .get("output_tokens")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(0);
                            }
                            completed = true;
                            break;
                        }
                        "error" | "response.failed" => {
                            return Err(CopilotClientError::Upstream(ResponseTransport::WebSocket));
                        }
                        _ => {}
                    }
                }
                WsMessage::Close(_) => {
                    return Err(CopilotClientError::StreamError(
                        "ws closed before response.completed".to_owned(),
                    ));
                }
                WsMessage::Ping(data) => {
                    let _ = conn.stream.send(WsMessage::Pong(data)).await;
                }
                _ => {}
            }
        }

        if !completed {
            return Err(CopilotClientError::StreamError(
                "ws stream ended before response.completed".to_owned(),
            ));
        }
        conn.responses = conn.responses.saturating_add(1);
        *guard = Some(conn);
        drop(guard);

        if let Some(timing) = &mut timing {
            timing.usage(usage);
        }
        let flush = timing.as_ref().map(|_| Instant::now());
        if let Some(tail_cmd) = dsl.finish() {
            if first_line_ms.is_none() {
                first_line_ms =
                    Some(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX));
            }
            *emitted_any = true;
            let item = match tail_cmd {
                Ok(cmd) => StreamedTurnItem::Command(cmd),
                Err(e) => StreamedTurnItem::ParseError(e),
            };
            record_lines(&mut timing, std::slice::from_ref(&item), &send, flush);
            tx.send(item)
                .await
                .map_err(|_| CopilotClientError::ReceiverClosed)?;
        }

        let ttft_val = ttft_ms.unwrap_or(0);
        let between_tokens_ms = first_token_at.map_or(0, |t| {
            u32::try_from(t.elapsed().as_millis()).unwrap_or(u32::MAX)
        });
        let stage_timings = StageTimings {
            transport_connect_ms,
            send_to_first_token_ms: u32::try_from(ttft_val).unwrap_or(u32::MAX),
            between_tokens_ms,
            line_ready_ms: first_line_ms
                .unwrap_or_else(|| u32::try_from(ttft_val).unwrap_or(u32::MAX)),
            ..StageTimings::default()
        };

        tx.send(StreamedTurnItem::Completed {
            ttft_ms: ttft_val,
            usage,
            stage_timings,
        })
        .await
        .map_err(|_| CopilotClientError::ReceiverClosed)
    }

    #[allow(clippy::too_many_lines)]
    async fn stream_once(
        &self,
        payload: &serde_json::Value,
        has_vision: bool,
        tx: &mpsc::Sender<StreamedTurnItem>,
        emitted_any: &mut bool,
        probe: Option<&mut Probe<'_>>,
    ) -> Result<(), CopilotClientError> {
        let mut timing = probe.map(Probe::attempt);
        let auth = self.token_provider.acquire_for_request().await?;
        let authorized = Instant::now();
        if let Some(timing) = &mut timing {
            timing.authorized(authorized);
        }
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
        let request = self.http.post(&url).headers(headers).json(payload);
        let sending = Instant::now();
        if let Some(timing) = &mut timing {
            timing.sending(InputTransport::HttpSse, None, sending);
        }
        let resp = request.send().await?;
        let send = SendTiming {
            transport: InputTransport::HttpSse,
            prior_ws_responses: None,
            authorized,
            sending,
            sent: Instant::now(),
        };
        if let Some(timing) = &mut timing {
            timing.sent(send.sent);
        }

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(CopilotClientError::ApiStatus { status, body });
        }

        let mut sse = SseEventParser::new();
        let mut dsl = DslLineStream::new();
        let mut ttft_ms: Option<u64> = None;
        let mut first_token_at: Option<Instant> = None;
        let mut first_line_ms: Option<u32> = None;
        let mut usage = None;
        let mut byte_stream = resp.bytes_stream();
        let turn_deadline = tokio::time::Instant::now() + Duration::from_secs(120);

        'response: while let Some(chunk_res) =
            tokio::time::timeout_at(turn_deadline, byte_stream.next())
                .await
                .map_err(|_| {
                    CopilotClientError::StreamError(
                        "http2 sse turn timed out after 120s".to_owned(),
                    )
                })?
        {
            let chunk = chunk_res?;
            if !chunk.is_empty()
                && let Some(timing) = &mut timing
            {
                timing.response();
            }
            let text = String::from_utf8_lossy(&chunk);
            for ev in sse.push_chunk(&text) {
                match ev {
                    SseResponseEvent::TextDelta(delta) => {
                        if ttft_ms.is_none() {
                            ttft_ms = Some(
                                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                            );
                            first_token_at = Some(Instant::now());
                        }
                        if let Some(timing) = &mut timing {
                            timing.text(&delta);
                        }
                        let lines = dsl.push_lines(&delta, parse_turn_line);
                        record_lines(&mut timing, &lines, &send, None);
                        for item in lines {
                            if !matches!(item, StreamedTurnItem::Progress(_)) {
                                first_line_ms.get_or_insert_with(|| {
                                    u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX)
                                });
                                *emitted_any = true;
                            }
                            tx.send(item)
                                .await
                                .map_err(|_| CopilotClientError::ReceiverClosed)?;
                        }
                    }
                    SseResponseEvent::Completed(u) => {
                        usage = Some(u);
                        // The DSL tail belongs to this response. A delayed HTTP
                        // trailer or another text event must not extend it.
                        break 'response;
                    }
                    SseResponseEvent::Error(_) => {
                        return Err(CopilotClientError::Upstream(ResponseTransport::Sse));
                    }
                }
            }
        }

        let usage = usage.ok_or_else(|| {
            CopilotClientError::StreamError("sse stream ended before response.completed".to_owned())
        })?;
        if let Some(timing) = &mut timing {
            timing.usage(usage);
        }
        let flush = timing.as_ref().map(|_| Instant::now());
        if let Some(tail_cmd) = dsl.finish() {
            if first_line_ms.is_none() {
                first_line_ms =
                    Some(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX));
            }
            *emitted_any = true;
            let item = match tail_cmd {
                Ok(cmd) => StreamedTurnItem::Command(cmd),
                Err(e) => StreamedTurnItem::ParseError(e),
            };
            record_lines(&mut timing, std::slice::from_ref(&item), &send, flush);
            tx.send(item)
                .await
                .map_err(|_| CopilotClientError::ReceiverClosed)?;
        }

        let ttft_val = ttft_ms.unwrap_or(0);
        let between_tokens_ms = first_token_at.map_or(0, |t| {
            u32::try_from(t.elapsed().as_millis()).unwrap_or(u32::MAX)
        });
        let stage_timings = StageTimings {
            send_to_first_token_ms: u32::try_from(ttft_val).unwrap_or(u32::MAX),
            between_tokens_ms,
            line_ready_ms: first_line_ms
                .unwrap_or_else(|| u32::try_from(ttft_val).unwrap_or(u32::MAX)),
            ..StageTimings::default()
        };

        tx.send(StreamedTurnItem::Completed {
            ttft_ms: ttft_val,
            usage,
            stage_timings,
        })
        .await
        .map_err(|_| CopilotClientError::ReceiverClosed)
    }
}

/// Serialize once for both socket attempts without cloning the observation.
/// Restore the HTTP envelope before the first await, in case SSE is needed.
fn ws_create_message(payload: &mut serde_json::Value) -> Result<WsMessage, CopilotClientError> {
    let fields = payload
        .as_object_mut()
        .expect("responses payload is an object");
    let stream = fields
        .remove("stream")
        .expect("streaming responses request");
    fields.insert("type".into(), "response.create".into());
    let wire = serde_json::to_string(fields);
    fields.remove("type");
    fields.insert("stream".into(), stream);
    wire.map(|text| WsMessage::Text(text.into()))
        .map_err(|e| CopilotClientError::StreamError(format!("invalid response.create: {e}")))
}

fn is_retryable(err: &CopilotClientError) -> bool {
    matches!(err, CopilotClientError::Http(_))
        || matches!(err, CopilotClientError::ApiStatus { status, .. } if *status >= 500)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn losing_the_receiver_releases_a_silent_socket_without_retry_or_replay() {
        use skydive_proto::{ExecutionMode, HostAuthLease};
        use tokio_tungstenite::accept_async;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = crate::StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "test-lease".into(),
            endpoint: Some(format!("http://{}", listener.local_addr().unwrap())),
            expires_at_unix_ms: u64::MAX,
            profile_generation: 1,
        });
        let (reports, mut timings) = mpsc::unbounded_channel();
        let mut client = CopilotResponsesClient::new(Arc::new(provider))
            .unwrap()
            .with_request_observer(Arc::new(move |t| {
                let _ = reports.send(t);
            }));
        client.prefer_ws = true;
        let prefix = ConversationPrefix::new("test", "Press Tab", ExecutionMode::Act);
        let tail = TemporalVisionBundle::default();
        let receive = async || {
            let (stream, _) = listener.accept().await.unwrap();
            accept_async(stream).await.unwrap()
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            let (tx, rx) = mpsc::channel(4);
            let (result, _connecting) =
                tokio::join!(client.stream_turn(&prefix, &tail, tx), async {
                    let peer = listener.accept().await.unwrap();
                    drop(rx);
                    peer
                });
            assert!(matches!(result, Err(CopilotClientError::ReceiverClosed)));
            let call = timings.try_recv().unwrap();
            assert!(call.ws_pool_lookup_us.is_some());
            assert_eq!(call.attempts.len(), 1);
            assert!(call.attempts[0].ws_connect_started_us.is_some());
            assert!(call.attempts[0].sending_us.is_none());

            let (ready, mut socket) = tokio::join!(client.prewarm_ws(), receive());
            assert!(ready.unwrap());
            for prior in 0..=1 {
                let (tx, _rx) = mpsc::channel(4);
                let (result, ()) = tokio::join!(client.stream_turn(&prefix, &tail, tx), async {
                    socket.next().await.unwrap().unwrap();
                    socket
                        .send(WsMessage::Text(r#"{"type":"response.completed"}"#.into()))
                        .await
                        .unwrap();
                });
                result.unwrap();
                let call = timings.try_recv().unwrap();
                assert_eq!(call.end, RequestEnd::Response);
                assert_eq!(call.attempts[0].prior_ws_responses, Some(prior));
                assert!(call.attempts[0].ws_connect_started_us.is_none());
                assert!(call.attempts[0].first_command_us.is_none());
            }
            for after_input in [true, false] {
                if !after_input {
                    let (ready, replacement) = tokio::join!(client.prewarm_ws(), receive());
                    assert!(ready.unwrap());
                    socket = replacement;
                }
                let (tx, mut rx) = mpsc::channel(4);
                let (result, ()) =
                    tokio::join!(client.stream_turn(&prefix, &tail, tx), async {
                        socket.next().await.unwrap().unwrap();
                        if after_input {
                            socket.send(WsMessage::Text(
                            r#"{"type":"response.output_text.delta","delta":"press Tab\n"}"#.into()
                        )).await.unwrap();
                            assert!(matches!(
                                rx.recv().await,
                                Some(StreamedTurnItem::Command(_))
                            ));
                        }
                        drop(rx);
                    });
                assert!(matches!(result, Err(CopilotClientError::ReceiverClosed)));
                assert!(!client.is_ws_warm().await);
                let call = timings.try_recv().unwrap();
                assert_eq!(call.end, RequestEnd::ReceiverClosed);
                assert_eq!(call.attempts.len(), 1);
                let attempt = &call.attempts[0];
                assert_eq!(
                    attempt.prior_ws_responses,
                    Some(if after_input { 2 } else { 0 })
                );
                assert_eq!(attempt.first_mutation_us.is_some(), after_input);
                assert!(call.usage.is_none());
            }
        })
        .await
        .expect("a closed receiver must not wait for the upstream deadline");
    }

    #[tokio::test]
    async fn sse_completion_flushes_only_its_own_tail_without_waiting_for_eof() {
        use skydive_proto::{ExecutionMode, HostAuthLease};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = crate::StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "test-lease".into(),
            endpoint: Some(format!("http://{}", listener.local_addr().unwrap())),
            expires_at_unix_ms: u64::MAX,
            profile_generation: 1,
        });
        let mut client = CopilotResponsesClient::new(Arc::new(provider)).unwrap();
        client.prefer_ws = false;
        let prefix = ConversationPrefix::new("test", "Press Tab", ExecutionMode::Act);
        let tail = TemporalVisionBundle::default();
        let (tx, mut rx) = mpsc::channel(4);
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(stream.read_u8().await.unwrap());
            }
            stream
                .write_all(concat!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"press T\"}\n\n",
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ab\"}\n\n",
                    "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":7}}}\n\n",
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"\\npress Space\\n\"}\n\n"
                ).as_bytes())
                .await
                .unwrap();
            stream
        };
        // Keep the response body open until the client finishes.
        let (_stream, result) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(serve, client.stream_turn(&prefix, &tail, tx))
        })
        .await
        .expect("a completed SSE response must not wait for the HTTP body to close");
        result.unwrap();
        assert!(matches!(
            rx.recv().await,
            Some(StreamedTurnItem::Command(CommandBody::Press { key })) if key == "Tab"
        ));
        assert!(matches!(
            rx.recv().await,
            Some(StreamedTurnItem::Completed { usage, .. }) if usage.input_tokens == 7
        ));
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn preparing_a_socket_retry_preserves_the_sse_fallback_body() {
        let mut request = serde_json::json!({
            "model": "test", "stream": true, "input": [{"content": [{"type": "input_image", "image_url": "data:image/webp;base64,Y3Vycg=="}]}]
        });
        let original = request.clone();
        let frame = ws_create_message(&mut request).unwrap();
        assert_eq!(request, original);
        let socket: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(socket["input"], original["input"]);
        assert_eq!(socket["type"], "response.create");
        assert!(socket.get("stream").is_none());
    }
}
