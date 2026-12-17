//! Axum + Tokio orchestrator running as an embedded local sidecar or standalone remote server.

pub mod duplex;
pub mod instant_router;
pub mod memory_vfs;
pub mod session;
pub mod turn_runner;
pub mod ws;

pub use duplex::{
    BackgroundSandboxPool, DirtyCropRegion, FullDuplexConfig, FullDuplexController,
    SandboxTaskOutcome, SandboxTaskSpec, WalkthroughExporter, WalkthroughStep,
};

pub use instant_router::{InstantRouter, REPEAT_SCROLL_WINDOW, is_browser};
pub use memory_vfs::{
    AttachmentChunkAssembler, DEFAULT_ATTACHMENT_CHUNK_BYTES, EncryptedMemoryVfs, HistoryPage,
    MEMORY_VFS_SCHEMA_VERSION, MemoryVfsError, PendingMutation, VfsSearchHit, normalize_vfs_path,
};
pub use session::{SessionActor, SessionConfig};
pub use turn_runner::{
    CopilotTurnRunner, MultiProviderTurnRunner, ScriptedTurnRunner, TurnFuture, TurnRunner,
};
pub use ws::{AppState, build_router};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bytes::Bytes;
    use skydive_proto::{
        ApprovalScope, ClientEvent, CommandBody, CommandUpdateOp, ExecutionMode, MouseButton,
        NackReason, Point, SafetyOutcome, ScreenFramePayload, ServerEvent,
    };
    use skydive_transport::in_memory_pair;

    use super::*;

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn session_actor_streams_commands_handles_steer_confirm_and_nack() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![
                CommandBody::Label {
                    title: "Selecting Q4 sheet".to_owned(),
                    at: None,
                },
                CommandBody::Move {
                    point: Point::new(318.0, 942.0),
                },
                CommandBody::Confirm {
                    reason: "Send report?".to_owned(),
                },
            ],
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(500.0, 500.0)),
            }],
        ]));

        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-test"), server, runner);
        let handle = tokio::spawn(actor.run());

        // 1. Handshake
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::SessionCreated { .. })
        ));

        // 2. Push initial frame & goal
        client.push_screen_frame(ScreenFramePayload {
            capture_ntp_ms: 1000,
            display_id: 0,
            width: 1440,
            height: 900,
            dirty_grid_256bit: [0; 32],
            frame_generation: 0,
            webp_bytes: Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
        });
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "e1".to_owned(),
                submission_id: "s1".to_owned(),
                text: "Format Q4 table".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
            })
            .await
            .unwrap();

        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::InputAccepted { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerLabelUpdated { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        // Confirm triggers safety started + confirm_required
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerSafetyStarted { .. })
        ));
        let check_id = match client.recv_event().await {
            Some(ServerEvent::ComputerSafetyFinished {
                check_id,
                outcome: SafetyOutcome::ConfirmRequired,
                ..
            }) => check_id,
            other => panic!("expected ConfirmRequired, got {other:?}"),
        };
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame {
                cached_input_tokens: 940,
                ..
            })
        ));

        // 3. Approve the held confirmation
        client
            .send_event(ClientEvent::ComputerSafetyDecision {
                check_id,
                approved: true,
                scope: ApprovalScope::Once,
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));

        // 4. Mid-flight steering cancels previous batch and triggers next turn
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "e2".to_owned(),
                submission_id: "s2".to_owned(),
                text: "Place legend at bottom".to_owned(),
                mode: ExecutionMode::Act,
                steer: true,
                partial: false,
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::InputAccepted { .. })
        ));
        match client.recv_event().await {
            Some(ServerEvent::ComputerCommands { updates, .. }) => {
                assert_eq!(updates[0].op, CommandUpdateOp::Cancelled);
            }
            other => panic!("expected Cancelled update, got {other:?}"),
        }
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        // 5. Nack triggers inspect escalation
        client
            .send_event(ClientEvent::ComputerInputNack {
                batch_seq: 2,
                aborted_from_command_id: "cmd-4".to_owned(),
                reason: NackReason::ModalDetected,
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerInspectStarted { .. })
        ));

        // 6. Stop cleanly
        client.send_event(ClientEvent::SessionStop).await.unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::SessionClosed { .. })
        ));
        handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn session_actor_suppresses_consecutive_inspect_loops() {
        use skydive_proto::{CommandExecutionResult, CommandTiming};

        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![CommandBody::Inspect],
            vec![CommandBody::Inspect],
            vec![CommandBody::Inspect],
        ]));
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-insp"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "i1".to_owned(),
                submission_id: "i1".to_owned(),
                text: "Verify Calculator".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        // Turn 1: Inspect is allowed.
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        // Send result -> Turn 2: Inspect is still allowed (2nd consecutive).
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 10,
                results: vec![CommandExecutionResult {
                    command_id: "cmd-1".to_owned(),
                    ok: true,
                    snapped_point: None,
                    error: None,
                    timing: CommandTiming::default(),
                }],
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        // Send result -> Turn 3: 3rd consecutive Inspect must be suppressed (goes straight to TelemetryFrame).
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 2,
                settled_in_ms: 10,
                results: vec![CommandExecutionResult {
                    command_id: "cmd-2".to_owned(),
                    ok: true,
                    snapped_point: None,
                    error: None,
                    timing: CommandTiming::default(),
                }],
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_suppresses_speculative_done_in_same_turn_as_mutating_action() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            CommandBody::Text {
                content: "hello".to_owned(),
            },
            CommandBody::Done {
                summary: "premature done".to_owned(),
            },
        ]]));
        let (mut client, server) = in_memory_pair(16);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-done-guard"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "d1".to_owned(),
                submission_id: "d1".to_owned(),
                text: "Type hello".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        // First command is `Text`, followed directly by `TelemetryFrame` (same-turn `Done` suppressed).
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_executes_instant_router_without_calling_turn_runner() {
        #[derive(Debug)]
        struct PanicTurnRunner;
        impl TurnRunner for PanicTurnRunner {
            fn stream_turn<'a>(
                &'a self,
                _prefix: &'a skydive_copilot::ConversationPrefix,
                _tail: &'a skydive_copilot::TemporalVisionBundle,
                _tx: tokio::sync::mpsc::Sender<skydive_copilot::StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                panic!("TurnRunner must not be invoked when InstantRouter handles a command");
            }
        }

        let (mut client, server) = in_memory_pair(16);
        let cfg = SessionConfig::sidecar("sess-instant").with_instant_router(true);
        let actor = SessionActor::new(cfg, server, Arc::new(PanicTurnRunner));
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "inst-1".to_owned(),
                submission_id: "inst-1".to_owned(),
                text: "please scroll down".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if matches!(updates[0].command, Some(CommandBody::Scroll { dy: -3, dx: 0 }))
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if matches!(updates[0].command, Some(CommandBody::Done { .. }))
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame {
                ttft_ms: 0,
                input_tokens: 0,
                ..
            })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_handles_partial_voice_clauses_and_barge_in_preemption() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![CommandBody::Move {
                point: Point::new(200.0, 200.0),
            }],
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(200.0, 200.0)),
            }],
        ]));
        let (mut client, server) = in_memory_pair(16);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-voice"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        // Mid-utterance partial voice clause starts acting before user finishes speaking.
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "v1".to_owned(),
                submission_id: "v1".to_owned(),
                text: "move to the search bar".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: true,
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::InputAccepted { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { .. })
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        // Full-duplex barge-in immediately cancels any pending batch.
        client
            .send_event(ClientEvent::VoiceBargeIn {
                speech_start_ntp_ms: 4_200,
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if updates[0].op == CommandUpdateOp::Cancelled
                    && updates[0].input_video_capture_ntp_ms == 4_200
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }
}
