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
    ClientTransport, DEFAULT_CONTROL_CAPACITY, ScreenObservation, ServerTransport, SharedFrameRing,
    in_memory_pair,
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
    async fn steering_backpressure_cannot_drop_the_hard_stop() {
        let controls = TaskControls::default();
        let lease = controls.claim("a".into(), ExecutionMode::Act).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        lease.connect(tx);
        controls.steer("a", "Use the other tab".into()).unwrap();
        assert!(controls.steer("a", "More".into()).is_err());
        assert!(controls.interrupt(true).unwrap());
        assert!(controls.active_id().is_none());
        assert!(matches!(
            rx.recv().await,
            Some(ClientEvent::InputTextAppend { .. })
        ));
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionStop));
    }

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
                visual_control: false,
                target_os: None,
                desktop_state: None,
                max_steps: None,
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
    fn temporal_evidence_replaces_as_a_unit_and_drops_unrelated_frames() {
        use skydive_proto::ContextFrame;
        let (client, server) = in_memory_pair(4);
        let sample = |ts| ContextFrame {
            frame: make_frame(ts),
            speech_onset: ts == 1,
        };
        let mut other_display = sample(2);
        other_display.frame.display_id = 3;
        let mut old_generation = sample(3);
        old_generation.frame.frame_generation = 100;
        let mut context = vec![
            sample(9),
            sample(7),
            sample(1),
            sample(7),
            sample(15),
            other_display,
            old_generation,
        ];
        for item in &mut context {
            item.frame.width = 128;
            item.frame.height = 80;
        }
        client.push_observation(make_frame(11), context);
        let obs = server.try_take_observation().unwrap();
        assert!(obs.context[0].speech_onset);
        assert_eq!(
            obs.context
                .iter()
                .map(|c| c.frame.capture_ntp_ms)
                .collect::<Vec<_>>(),
            [1, 7, 9]
        );
        client.push_observation(make_frame(11), obs.context);
        client.push_screen_frame(make_frame(12));
        assert!(server.try_take_observation().unwrap().context.is_empty());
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
