//! Isolated SkyLink policies on one device grant. The controller never receives credentials.

use std::collections::HashSet;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Write};
use std::num::NonZeroU32;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use skydive_copilot::client::ResponseTransport;
use skydive_copilot::{
    ConversationPrefix, CopilotClientError, CopilotResponsesClient, StreamedTurnItem,
    TemporalVisionBundle, TokenProvider,
};
use skydive_proto::ReasoningEffort;
use skydive_server::{TurnFuture, TurnPolicy, TurnRunner, build_router_with_policy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    profile: String,
    lanes: Vec<Lane>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lane {
    #[serde(rename = "lane")]
    name: String,
    model: String,
    actor_effort: ReasoningEffort,
    review_effort: ReasoningEffort,
    check_window: NonZeroU32,
}

fn identifier(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

impl Profile {
    fn valid(&self) -> bool {
        let mut names = HashSet::new();
        identifier(&self.profile)
            && (1..=16).contains(&self.lanes.len())
            && self.lanes.iter().all(|p| {
                identifier(&p.name)
                    && names.insert(&p.name)
                    && super::valid_model(&p.model)
                    && p.actor_effort != ReasoningEffort::Minimal
                    && p.review_effort != ReasoningEffort::Minimal
            })
    }
}

#[derive(Debug)]
struct Meter {
    client: CopilotResponsesClient,
    log: File,
}

fn category(err: &CopilotClientError) -> &'static str {
    match err {
        CopilotClientError::Auth(_) => "auth",
        CopilotClientError::Http(_) => "transport",
        CopilotClientError::ApiStatus { .. } => "api",
        CopilotClientError::Upstream(ResponseTransport::WebSocket) => "ws_upstream",
        CopilotClientError::Upstream(ResponseTransport::Sse) => "sse_upstream",
        CopilotClientError::StreamError(s) if s.starts_with("ws recv failed:") => "ws_receive",
        CopilotClientError::StreamError(s) if s.starts_with("ws closed before") => "ws_close",
        CopilotClientError::StreamError(s) if s.starts_with("ws stream ended before") => "ws_eof",
        CopilotClientError::StreamError(s) if s.starts_with("sse stream ended before") => "sse_eof",
        CopilotClientError::StreamError(s) if s.starts_with("ws turn timed out") => "ws_timeout",
        CopilotClientError::StreamError(s) if s.starts_with("http2 sse turn timed out") => {
            "sse_timeout"
        }
        CopilotClientError::StreamError(_) => "stream",
    }
}

fn record(mut log: &File, event: &serde_json::Value) -> Result<(), CopilotClientError> {
    let mut line = event.to_string();
    line.push('\n');
    log.write_all(line.as_bytes())
        .map_err(|_| CopilotClientError::StreamError("usage meter unavailable".into()))
}

impl TurnRunner for Meter {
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
            let started = Instant::now();
            let effort = prefix.reasoning_effort();
            let (inbox, mut rx) = mpsc::channel(tx.max_capacity());
            let forward = async {
                let mut emitted = false;
                let mut completion = None;
                while let Some(item) = rx.recv().await {
                    if matches!(item, StreamedTurnItem::Completed { .. }) {
                        completion = Some(item);
                        continue;
                    }
                    emitted |= matches!(item, StreamedTurnItem::Command(_));
                    // Drain even on disconnect: the response must not leak into the next turn.
                    let _ = tx.send(item).await;
                }
                (emitted, completion)
            };
            let (result, (emitted, completion)) = tokio::join!(
                self.client.stream_turn_with_transport(prefix, tail, inbox),
                forward
            );
            let ms = started.elapsed().as_millis();
            let (Ok(transport), Some(item @ StreamedTurnItem::Completed { usage, ttft_ms, .. })) =
                (result.as_ref(), completion)
            else {
                let error = result.as_ref().err().map_or("missing_completion", category);
                record(
                    &self.log,
                    &json!({
                        "effort": effort, "error": error, "emitted_command": emitted, "ms": ms
                    }),
                )?;
                return Err(CopilotClientError::StreamError(error.into()));
            };
            record(
                &self.log,
                &json!({
                    "effort": effort, "transport": transport, "input": usage.input_tokens,
                    "cached": usage.cached_input_tokens, "output": usage.output_tokens,
                    "ttft_ms": ttft_ms, "ms": ms
                }),
            )?;
            tx.send(item)
                .await
                .map_err(|_| CopilotClientError::StreamError("consumer disconnected".into()))
        })
    }
}

fn private_socket(path: &Path) -> io::Result<UnixListener> {
    let socket = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(socket)
}

fn add_profile(
    root: &Path,
    request: &Profile,
    provider: &Arc<dyn TokenProvider>,
    services: &mut JoinSet<io::Result<()>>,
) -> io::Result<()> {
    if !request.valid() || services.len() + request.lanes.len() > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid policy",
        ));
    }
    let dir = root.join(&request.profile);
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    builder.create(&dir)?;
    builder.create(dir.join("links"))?;
    builder.create(dir.join("usage"))?;
    // Bind every socket before advertising any lane. Never replace an existing profile.
    let mut prepared = Vec::new();
    for lane in &request.lanes {
        let listener = private_socket(&dir.join(format!("links/{}.sock", lane.name)))?;
        let log = File::options()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(format!("usage/{}.jsonl", lane.name)))?;
        let client = CopilotResponsesClient::new(Arc::clone(provider))
            .map_err(|_| io::Error::other("client setup failed"))?;
        let runner = Meter { client, log };
        let policy = TurnPolicy {
            actor_effort: lane.actor_effort,
            review_effort: lane.review_effort,
            check_window: Some(lane.check_window),
        };
        let router = build_router_with_policy(Arc::new(runner), lane.model.clone(), policy);
        prepared.push((listener, router));
    }
    let tmp = dir.join("lanes.pending");
    let mut manifest = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    serde_json::to_writer(&mut manifest, &request.lanes)?;
    manifest.sync_all()?;
    fs::rename(tmp, dir.join("lanes.json"))?;
    for (listener, router) in prepared {
        services.spawn(async move { axum::serve(listener, router).await });
    }
    Ok(())
}

async fn configure(
    stream: &mut UnixStream,
    root: &Path,
    provider: &Arc<dyn TokenProvider>,
    services: &mut JoinSet<io::Result<()>>,
) -> io::Result<()> {
    let mut input = Vec::new();
    stream.take(8193).read_to_end(&mut input).await?;
    let response = if input.len() > 8192 {
        "invalid\n"
    } else if let Ok(request) = serde_json::from_slice::<Profile>(&input) {
        match add_profile(root, &request, provider, services) {
            Ok(()) => "ready\n",
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => "exists\n",
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => "invalid\n",
            Err(_) => "create_failed\n",
        }
    } else {
        "invalid\n"
    };
    stream.write_all(response.as_bytes()).await
}

pub(super) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::current_dir()?;
    let info = dir.metadata()?;
    if info.mode() & 0o077 != 0 {
        return Err("evaluation pool requires an owner-only working directory".into());
    }
    let root = dir.join("profiles");
    DirBuilder::new().mode(0o700).create(&root)?;
    let provider = super::device_login()
        .await
        .map_err(|_| "device authorization failed")?;
    provider
        .acquire_for_request()
        .await
        .map_err(|_| "initial lease unavailable")?;
    let control = private_socket(&dir.join("control.sock"))?;
    let mut services = JoinSet::new();
    loop {
        tokio::select! {
            _ = services.join_next(), if !services.is_empty() => return Err("pool lane exited".into()),
            result = control.accept() => {
                let (mut stream, _) = result?;
                if stream.peer_cred().is_ok_and(|peer| peer.uid() == info.uid()) {
                    let operation = configure(&mut stream, &root, &provider, &mut services);
                    if !matches!(tokio::time::timeout(Duration::from_secs(5), operation).await, Ok(Ok(()))) {
                        tracing::warn!("Pool control exchange interrupted; inspect the manifest before retrying");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
    use skydive_copilot::StaticTokenProvider;
    use skydive_proto::{ExecutionMode, HostAuthLease};

    fn provider(endpoint: String) -> Arc<dyn TokenProvider> {
        Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "fixture".into(),
            profile_generation: 1,
            endpoint: Some(endpoint),
            expires_at_unix_ms: u64::MAX,
        }))
    }

    #[test]
    fn profiles_do_not_alias_or_escape_other_lanes() {
        let lane = json!({"lane":"actor", "model":"model", "actor_effort":"high",
                          "review_effort":"low", "check_window":50});
        let valid = |name: &str, lanes: serde_json::Value| {
            serde_json::from_value::<Profile>(json!({"profile":name,"lanes":lanes}))
                .is_ok_and(|p| p.valid())
        };
        assert!(valid("fresh", json!([lane])));
        assert!(!valid("../other", json!([lane])));
        assert!(!valid("duplicate", json!([lane, lane])));
        assert!(!valid("unknown", json!([{"extra":true}])));
    }

    #[test]
    fn error_summary_never_contains_upstream_text() {
        for (message, expected) in [
            ("ws recv failed: private", "ws_receive"),
            ("private", "stream"),
        ] {
            assert_eq!(
                category(&CopilotClientError::StreamError(message.into())),
                expected
            );
        }
    }

    #[tokio::test]
    async fn adding_another_profile_does_not_replace_a_live_lane() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("pool-{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&root)?;
        let auth = provider("http://127.0.0.1:0".into());
        let mut services = JoinSet::new();
        for (profile, effort, expected) in [
            ("first", "low", "ready\n"),
            ("second", "high", "ready\n"),
            ("first", "medium", "exists\n"),
        ] {
            let body = json!({"profile":profile,"lanes":[{"lane":"a","model":"model",
                "actor_effort":effort,"review_effort":"low","check_window":50}]});
            let (mut client, mut control) = UnixStream::pair()?;
            client.write_all(body.to_string().as_bytes()).await?;
            client.shutdown().await?;
            configure(&mut control, &root, &auth, &mut services).await?;
            drop(control);
            let mut reply = String::new();
            client.read_to_string(&mut reply).await?;
            assert_eq!(reply, expected);
        }
        assert_eq!(services.len(), 2);
        for (profile, effort) in [("first", "low"), ("second", "high")] {
            let dir = root.join(profile);
            let lanes: Vec<Lane> = serde_json::from_reader(File::open(dir.join("lanes.json"))?)?;
            assert_eq!(json!(lanes[0].actor_effort), effort);
            let socket = dir.join("links/a.sock");
            assert_eq!(socket.metadata()?.mode() & 0o077, 0);
            let mut client = UnixStream::connect(socket).await?;
            client.write_all(b"GET /healthz HTTP/1.0\r\n\r\n").await?;
            let mut response = String::new();
            client.read_to_string(&mut response).await?;
            assert!(response.ends_with("\r\n\r\nok"));
            assert_eq!(dir.join("usage/a.jsonl").metadata()?.len(), 0);
        }
        services.shutdown().await;
        fs::remove_dir_all(root)
    }

    async fn fake_upstream(mut socket: WebSocket) {
        let Some(Ok(Message::Text(body))) = socket.recv().await else {
            return;
        };
        let request: serde_json::Value = serde_json::from_str(&body).expect("request");
        // A dropped review before any output can fall back to SSE. An actor command cannot.
        if request["reasoning"]["effort"] == "high" {
            for event in [
                json!({"type":"response.output_text.delta","delta":"move 20,30\n"}),
                json!({"type":"response.failed","error":{"message":"ws recv failed: private upstream detail"}}),
            ] {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .await
                    .expect("send");
            }
        }
    }

    #[tokio::test]
    async fn meter_distinguishes_fallback_from_interruption_after_output()
    -> Result<(), Box<dyn std::error::Error>> {
        let api = axum::Router::new().route("/responses", axum::routing::get(
            |ws: WebSocketUpgrade| async { ws.on_upgrade(fake_upstream) }
        ).post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
            assert_eq!(body["reasoning"]["effort"], "low");
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":42}}}\n\n"
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let auth = provider(format!("http://{}", listener.local_addr()?));
        let server = tokio::spawn(async move { axum::serve(listener, api).await });
        let path = std::env::temp_dir().join(format!("meter-{}.jsonl", std::process::id()));
        let meter = Meter {
            client: CopilotResponsesClient::new(auth)?,
            log: File::create_new(&path)?,
        };
        let mut prefix = ConversationPrefix::new("model", "private input", ExecutionMode::Act);
        prefix.set_efforts(ReasoningEffort::High, ReasoningEffort::Low);
        let tail = TemporalVisionBundle {
            prev_keyframe_webp: None,
            curr_screen_webp: bytes::Bytes::new(),
            cursor_crop_2x_webp: None,
            inspect_summary: None,
        };
        let (tx, mut rx) = mpsc::channel(2);
        let error = meter
            .stream_turn(&prefix, &tail, tx)
            .await
            .expect_err("interrupted");
        assert!(!error.to_string().contains("private"));
        assert!(matches!(
            rx.recv().await,
            Some(StreamedTurnItem::Command(_))
        ));
        assert!(rx.recv().await.is_none());
        let (tx, mut rx) = mpsc::channel(2);
        meter
            .stream_turn(&prefix.review_view("check"), &tail, tx)
            .await?;
        assert!(matches!(
            rx.recv().await,
            Some(StreamedTurnItem::Completed { .. })
        ));
        server.abort();
        let text = fs::read_to_string(&path)?;
        fs::remove_file(path)?;
        assert!(!text.contains("private"));
        let rows: Vec<serde_json::Value> = text
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["error"], "ws_upstream");
        assert_eq!(rows[0]["emitted_command"], true);
        assert_eq!(rows[0]["effort"], "high");
        assert!(rows[0].get("input").is_none());
        assert_eq!(rows[1]["transport"], "sse");
        assert_eq!(rows[1]["effort"], "low");
        assert_eq!(rows[1]["input"], 42);
        Ok(())
    }

    #[tokio::test]
    async fn sse_failure_and_eof_after_output_neither_complete_nor_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let count = Arc::new(AtomicUsize::new(0));
        let requests = Arc::clone(&count);
        let api = axum::Router::new().route("/responses", axum::routing::post(move || {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            async move {
                let delta = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"move 20,30\\n\"}\n\n";
                if n == 0 {
                    format!("{delta}data: {{\"type\":\"error\",\"message\":\"private\"}}\n\n")
                } else {
                    delta.to_owned()
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let client =
            CopilotResponsesClient::new(provider(format!("http://{}", listener.local_addr()?)))?;
        let server = tokio::spawn(async move { axum::serve(listener, api).await });
        let prefix = ConversationPrefix::new("model", "test", ExecutionMode::Act);
        let tail = TemporalVisionBundle {
            prev_keyframe_webp: None,
            curr_screen_webp: bytes::Bytes::new(),
            cursor_crop_2x_webp: None,
            inspect_summary: None,
        };
        for expected in ["sse_upstream", "sse_eof"] {
            let (tx, mut rx) = mpsc::channel(4);
            let error = client
                .stream_turn(&prefix, &tail, tx)
                .await
                .expect_err("interrupted");
            assert_eq!(category(&error), expected);
            assert!(!error.to_string().contains("private"));
            assert!(matches!(
                rx.recv().await,
                Some(StreamedTurnItem::Command(_))
            ));
            assert!(rx.recv().await.is_none());
        }
        server.abort();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        Ok(())
    }
}
