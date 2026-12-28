//! Axum HTTP/2 WebSocket router exposing `/healthz` and `/v1/skylink` binary multiplexing.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::get;
use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use skydive_copilot::DEFAULT_COPILOT_MODEL;
use skydive_proto::{
    ClientEvent, ContextFrame, CursorCropPayload, Envelope, FrameFlags, FrameType,
    MAX_CONTEXT_FRAMES, ScreenFramePayload, ServerMode, SessionCapabilities,
};
use skydive_transport::{DEFAULT_CONTROL_CAPACITY, in_memory_pair};

use crate::session::{SessionActor, SessionConfig, TurnPolicy};
use crate::turn_runner::TurnRunner;

/// Shared Axum router state.
#[derive(Debug, Clone)]
pub struct AppState {
    runner: Arc<dyn TurnRunner>,
    next_session_id: Arc<AtomicU64>,
    model: String,
    policy: TurnPolicy,
}

/// Builds the Axum router with `/healthz` and `/v1/skylink`.
pub fn build_router(runner: Arc<dyn TurnRunner>) -> Router {
    build_router_with_policy(
        runner,
        DEFAULT_COPILOT_MODEL.to_owned(),
        TurnPolicy::default(),
    )
}

/// Build a remote service with a single, operator-selected inference policy.
pub fn build_router_with_policy(
    runner: Arc<dyn TurnRunner>,
    model: String,
    policy: TurnPolicy,
) -> Router {
    let state = AppState {
        runner,
        next_session_id: Arc::new(AtomicU64::new(1)),
        model,
        policy,
    };
    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/skylink", get(skylink_ws_handler))
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

async fn skylink_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_skylink_socket(socket, state))
}

async fn handle_skylink_socket(socket: WebSocket, state: AppState) {
    let session_num = state.next_session_id.fetch_add(1, Ordering::Relaxed);
    let config = SessionConfig {
        session_id: format!("remote-{session_num}"),
        server_mode: ServerMode::Remote,
        model: state.model,
        policy: state.policy,
        capabilities: SessionCapabilities::default(),
        enable_instant_router: false,
    };

    let (mut client_tx_rx, server_transport) = in_memory_pair(DEFAULT_CONTROL_CAPACITY);
    let actor = SessionActor::new(config, server_transport, Arc::clone(&state.runner));
    let actor_task = tokio::spawn(async move {
        if let Err(err) = actor.run().await {
            tracing::warn!(error = %err, "remote SkyLink session exited with error");
        }
    });

    let (mut ws_sink, mut ws_stream) = socket.split();
    let mut context = Vec::new();

    loop {
        tokio::select! {
            maybe_srv = client_tx_rx.recv_event() => {
                let Some(srv_event) = maybe_srv else { break; };
                let Ok(json) = serde_json::to_vec(&srv_event) else { continue; };
                let Ok(env) = Envelope::new(FrameType::ControlJson, FrameFlags::NONE, json) else { continue; };
                let Ok(encoded) = env.encode() else { continue; };
                if ws_sink.send(Message::Binary(encoded)).await.is_err() {
                    break;
                }
            }
            maybe_msg = ws_stream.next() => {
                let Some(Ok(msg)) = maybe_msg else { break; };
                match msg {
                    Message::Binary(bin) => {
                        let Ok(env) = Envelope::decode(Bytes::from(bin.to_vec())) else {
                            continue;
                        };
                        match env.frame_type {
                            FrameType::ControlJson => {
                                context.clear();
                                if let Ok(ev) = serde_json::from_slice::<ClientEvent>(&env.payload)
                                    && client_tx_rx.send_event(ev).await.is_err()
                                {
                                    break;
                                }
                            }
                            FrameType::ContextFrameWebP => {
                                if context.len() < MAX_CONTEXT_FRAMES
                                    && let Ok(frame) = ScreenFramePayload::decode_with_flags(env.payload, env.flags)
                                {
                                    context.push(ContextFrame {
                                        frame,
                                        speech_onset: env.flags.contains(FrameFlags::SPEECH_ONSET),
                                    });
                                }
                            }
                            FrameType::ScreenFrameWebP => {
                                let previews = std::mem::take(&mut context);
                                if let Ok(frame) =
                                    ScreenFramePayload::decode_with_flags(env.payload, env.flags)
                                {
                                    client_tx_rx.push_observation(frame, previews);
                                }
                            }
                            FrameType::CursorCropWebP => {
                                if let Ok(crop) = CursorCropPayload::decode(env.payload) {
                                    client_tx_rx.push_cursor_crop(crop);
                                }
                            }
                            FrameType::SharedMemoryDescriptor | FrameType::AudioOpusFrame => {}
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    }

    actor_task.abort();
}
