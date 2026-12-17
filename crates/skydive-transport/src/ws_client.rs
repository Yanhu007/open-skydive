//! Remote HTTP/2 WebSocket `SkyLink v1` binary multiplexing client connector.

use bytes::Bytes;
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
        loop {
            tokio::select! {
                maybe_ev = bridge_server.recv_event() => {
                    let Some(ev) = maybe_ev else { break; };
                    let Ok(json) = serde_json::to_vec(&ev) else { continue; };
                    let Ok(env) = Envelope::new(FrameType::ControlJson, FrameFlags::NONE, json) else { continue; };
                    let Ok(encoded) = env.encode() else { continue; };
                    if ws_sink.send(Message::Binary(encoded)).await.is_err() {
                        break;
                    }
                }
                maybe_frame = screen_slot.recv() => {
                    let Some(frame) = maybe_frame else { break; };
                    let (flags, payload) = frame.encode_with_flags();
                    let Ok(env) = Envelope::new(FrameType::ScreenFrameWebP, flags, payload) else { continue; };
                    let Ok(encoded) = env.encode() else { continue; };
                    if ws_sink.send(Message::Binary(encoded)).await.is_err() {
                        break;
                    }
                }
                maybe_msg = ws_rx.next() => {
                    let Some(Ok(msg)) = maybe_msg else { break; };
                    match msg {
                        Message::Binary(bin) => {
                            if let Ok(env) = Envelope::decode(Bytes::from(bin.to_vec()))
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
            }
        }
    });

    Ok(client)
}
