//! Remote HTTP/2 WebSocket `SkyLink v1` binary multiplexing client connector.

use futures_util::{SinkExt as _, StreamExt as _};
use skydive_proto::{Envelope, FrameFlags, FrameType, ServerEvent};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::channel::{ClientTransport, DEFAULT_CONTROL_CAPACITY, in_memory_pair};
use crate::error::TransportError;

/// Connects to a remote `skydive-server` `/v1/skylink` WebSocket endpoint and returns a standard
/// [`ClientTransport`] bridged to the remote binary stream.
pub async fn connect_remote_skylink(ws_url: &str) -> Result<ClientTransport, TransportError> {
    let (ws_stream, _) = connect_async(ws_url)
        .await
        .map_err(|e| TransportError::Io(std::io::Error::other(e.to_string())))?;

    let (client, mut bridge_server) = in_memory_pair(DEFAULT_CONTROL_CAPACITY);
    let screen_slot = bridge_server.screen_slot();
    let (mut ws_sink, mut ws_rx) = ws_stream.split();

    tokio::spawn(async move {
        'bridge: loop {
            tokio::select! {
                biased;
                maybe_msg = ws_rx.next() => {
                    let Some(Ok(msg)) = maybe_msg else { break; };
                    match msg {
                        Message::Binary(bin) => {
                            if let Ok(env) = Envelope::decode(bin)
                                && env.frame_type == FrameType::ControlJson
                                && let Ok(srv_ev) = serde_json::from_slice::<ServerEvent>(&env.payload)
                                && bridge_server.send_event(srv_ev).await.is_err()
                            {
                                break;
                            }
                        }
                        Message::Close(_) => break,
                        _ => {}
                    }
                }
                // Flush the observation before the result that opens its next model turn.
                maybe_frame = screen_slot.recv() => {
                    let Some(observation) = maybe_frame else { break; };
                    let mut frames = Vec::with_capacity(observation.context.len() + 2);
                    for preview in observation.context {
                        let (mut flags, payload) = preview.frame.encode_with_flags();
                        if preview.speech_onset {
                            flags = flags.union(FrameFlags::SPEECH_ONSET);
                        }
                        frames.push((FrameType::ContextFrameWebP, flags, payload));
                    }
                    let (flags, payload) = observation.current.encode_with_flags();
                    frames.push((FrameType::ScreenFrameWebP, flags, payload));
                    if let Some(crop) = bridge_server.try_take_cursor_crop() {
                        frames.push((FrameType::CursorCropWebP, FrameFlags::NONE, crop.encode()));
                    }
                    for (kind, flags, payload) in frames {
                        let Ok(encoded) = Envelope::new(kind, flags, payload).and_then(|env| env.encode()) else {
                            tracing::error!("invalid outgoing SkyLink observation");
                            break 'bridge;
                        };
                        if ws_sink.send(Message::Binary(encoded)).await.is_err() {
                            break 'bridge;
                        }
                    }
                }
                maybe_ev = bridge_server.recv_event() => {
                    let Some(ev) = maybe_ev else { break; };
                    let Ok(json) = serde_json::to_vec(&ev) else { continue; };
                    let Ok(env) = Envelope::new(FrameType::ControlJson, FrameFlags::NONE, json) else { continue; };
                    let Ok(encoded) = env.encode() else { continue; };
                    if ws_sink.send(Message::Binary(encoded)).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    Ok(client)
}
