//! `SkyLink v1` realtime transport: backpressure-safe newest-frame replacement,
//! local Sidecar channels, shared-memory ring descriptors, and binary stream multiplexing.

pub mod channel;
pub mod error;
pub mod latest_slot;
pub mod shm;
pub mod stream_mux;
mod task_control;
#[cfg(feature = "webrtc-compat")]
pub mod webrtc_compat;
pub mod ws_client;

pub use channel::{
    ClientTransport, DEFAULT_CONTROL_CAPACITY, ServerTransport, SharedFrameRing, in_memory_pair,
};
pub use error::TransportError;
pub use latest_slot::LatestFrameSlot;
pub use shm::OsSharedFrameRing;
pub use stream_mux::StreamMux;
pub use task_control::{TaskControls, TaskLease};
#[cfg(feature = "webrtc-compat")]
pub use webrtc_compat::{WebRtcCompatAdapter, WebRtcCompatConfig, WebRtcPacket};
pub use ws_client::connect_remote_skylink;

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use skydive_proto::{
        ClientEvent, ExecutionMode, FrameFlags, FrameType, ScreenFramePayload, ServerEvent,
        ServerMode, SessionCapabilities,
    };

    use super::*;

    #[tokio::test]
    async fn newest_frame_slot_drops_stale_frames_while_control_events_stay_ordered() {
        let (mut client, mut server) = in_memory_pair(16);

        assert!(!client.push_screen_frame(make_frame(1)));
        assert!(client.push_screen_frame(make_frame(2)));
        assert!(client.push_screen_frame(make_frame(3)));
        assert_eq!(client.dropped_screen_frames(), 2);

        let latest = server.recv_screen_frame().await.unwrap();
        assert_eq!(latest.capture_ntp_ms, 3);

        client.send_event(ClientEvent::SessionPause).await.unwrap();
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "c1".to_owned(),
                submission_id: "s1".to_owned(),
                text: "steer".to_owned(),
                mode: ExecutionMode::Act,
                steer: true,
                partial: false,
                target_os: None,
            })
            .await
            .unwrap();

        assert_eq!(server.recv_event().await, Some(ClientEvent::SessionPause));
        assert!(matches!(
            server.recv_event().await,
            Some(ClientEvent::InputTextAppend { steer: true, .. })
        ));

        server
            .send_event(ServerEvent::SessionCreated {
                session_id: "sess".to_owned(),
                server_mode: ServerMode::Sidecar,
                model: "gpt-6.1-terra".to_owned(),
                capabilities: SessionCapabilities::default(),
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::SessionCreated { .. })
        ));
    }

    #[test]
    fn shared_frame_ring_detects_overwritten_generations() {
        let ring = SharedFrameRing::new(2);
        let d1 = ring.write(Bytes::from_static(b"frame-1"));
        let d2 = ring.write(Bytes::from_static(b"frame-2"));
        assert_eq!(ring.read(d1).unwrap(), Bytes::from_static(b"frame-1"));
        assert_eq!(ring.read(d2).unwrap(), Bytes::from_static(b"frame-2"));

        let d3 = ring.write(Bytes::from_static(b"frame-3"));
        assert!(matches!(
            ring.read(d1),
            Err(TransportError::StaleShmSlot { .. })
        ));
        assert_eq!(ring.read(d3).unwrap(), Bytes::from_static(b"frame-3"));
    }

    #[tokio::test]
    async fn stream_mux_multiplexes_control_and_media_frames_over_duplex() {
        let (a, b) = tokio::io::duplex(4096);
        let mut writer = StreamMux::new(a);
        let mut reader = StreamMux::new(b);

        let frame = make_frame(999);
        let frame_env = skydive_proto::Envelope::new(
            FrameType::ScreenFrameWebP,
            FrameFlags::KEYFRAME,
            frame.encode(),
        )
        .unwrap();

        writer.write_envelope(&frame_env).await.unwrap();
        writer
            .write_control_json(&ClientEvent::AnnotationsClear, true)
            .await
            .unwrap();

        let got_frame = reader.read_envelope().await.unwrap().unwrap();
        assert_eq!(got_frame.frame_type, FrameType::ScreenFrameWebP);
        assert_eq!(
            ScreenFramePayload::decode(got_frame.payload).unwrap(),
            frame
        );

        let got_ctrl = reader.read_envelope().await.unwrap().unwrap();
        assert_eq!(got_ctrl.frame_type, FrameType::ControlJson);
        assert!(got_ctrl.flags.contains(FrameFlags::PRIORITY));
        let event: ClientEvent =
            StreamMux::<tokio::io::DuplexStream>::decode_control_json(&got_ctrl).unwrap();
        assert_eq!(event, ClientEvent::AnnotationsClear);
    }

    fn make_frame(ts: u64) -> ScreenFramePayload {
        ScreenFramePayload {
            capture_ntp_ms: ts,
            display_id: 0,
            width: 1440,
            height: 900,
            dirty_grid_256bit: [0; 32],
            frame_generation: 0,
            webp_bytes: Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
        }
    }
}
