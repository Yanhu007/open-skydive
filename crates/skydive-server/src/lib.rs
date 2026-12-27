//! Axum + Tokio orchestrator running as an embedded local sidecar or standalone remote server.

pub mod duplex;
pub mod instant_router;
pub mod memory_vfs;
pub mod session;
pub mod turn_runner;
mod verification;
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
pub use session::{SessionActor, SessionConfig, TurnPolicy};
pub use turn_runner::{
    CopilotTurnRunner, MultiProviderTurnRunner, ScriptedTurnRunner, TurnFuture, TurnRunner,
};
pub use ws::{AppState, build_router, build_router_with_policy};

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
                target_os: None,
                max_steps: None,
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
                target_os: None,
                max_steps: None,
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
                target_os: None,
                max_steps: None,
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
                target_os: None,
                max_steps: None,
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
                target_os: None,
                max_steps: None,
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
                target_os: None,
                max_steps: None,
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

    #[tokio::test]
    async fn session_actor_retries_in_turn_when_first_attempt_emits_zero_commands() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![],
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(500.0, 500.0)),
            }],
        ]));
        let (mut client, server) = in_memory_pair(16);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-retry"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "r1".to_owned(),
                submission_id: "r1".to_owned(),
                text: "Click OK".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::InputAccepted { .. })
        ));
        // Empty first attempt must be retried in-turn, delivering the Click directly before TelemetryFrame.
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if matches!(updates[0].command, Some(CommandBody::Click { .. }))
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_caps_mutating_actions_per_turn_and_truncates_after_open_app() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            // Turn 1: 9 mutating clicks must be hard-capped at 6.
            (0..9u16)
                .map(|i| CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(100.0 + f32::from(i) * 10.0, 200.0)),
                })
                .collect(),
            // Turn 2: OpenApp followed by speculative Text/Press must truncate right after OpenApp.
            vec![
                CommandBody::OpenApp {
                    target: "powershell".to_owned(),
                },
                CommandBody::Text {
                    content: "echo blind".to_owned(),
                },
                CommandBody::Press {
                    key: "enter".to_owned(),
                },
            ],
        ]));
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-cap"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "c1".to_owned(),
                submission_id: "c1".to_owned(),
                text: "Fill cells".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        let mut turn1_cmds = 0usize;
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { .. } => turn1_cmds += 1,
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(turn1_cmds, 6, "mutating actions per turn must cap at 6");

        // Trigger Turn 2 via command results
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 10,
                results: vec![],
            })
            .await
            .unwrap();

        let mut turn2_cmds = Vec::new();
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    if let Some(cmd) = updates.into_iter().next().and_then(|u| u.command) {
                        turn2_cmds.push(cmd);
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(turn2_cmds.len(), 1);
        assert!(matches!(turn2_cmds[0], CommandBody::OpenApp { .. }));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_truncates_multi_cell_tab_newline_packed_text_and_trailing_commands() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(140.0, 570.0)),
            },
            CommandBody::Text {
                content: "Year\tCA\tFA\tOA\n2015\t0.1\t0.2\t0.3\n2016\t0.4\t0.5\t0.6".to_owned(),
            },
            CommandBody::Hotkey {
                keys: vec!["ctrl".to_owned(), "s".to_owned()],
            },
        ]]));
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-text-cap"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "t1".to_owned(),
                submission_id: "t1".to_owned(),
                text: "Fill balance sheet".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        let mut cmds = Vec::new();
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    if let Some(cmd) = updates.into_iter().next().and_then(|u| u.command) {
                        cmds.push(cmd);
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        // Click (1) + Text truncated to 4 separators (5) = 6; trailing ctrl+s must be dropped.
        assert_eq!(cmds.len(), 2);
        assert!(matches!(cmds[0], CommandBody::Click { .. }));
        match &cmds[1] {
            CommandBody::Text { content } => {
                assert_eq!(content, "Year\tCA\tFA\tOA\n2015");
            }
            other => panic!("expected truncated Text command, got {other:?}"),
        }

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_truncates_after_text_and_enter_submission() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            CommandBody::Text {
                content: "ls -la".to_owned(),
            },
            CommandBody::Press {
                key: "enter".to_owned(),
            },
            CommandBody::Text {
                content: "rm -rf /tmp/blind".to_owned(),
            },
            CommandBody::Press {
                key: "enter".to_owned(),
            },
        ]]));
        let (mut client, server) = in_memory_pair(16);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-enter-cap"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "e1".to_owned(),
                submission_id: "e1".to_owned(),
                text: "List files".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("linux".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        let mut cmds = Vec::new();
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    if let Some(cmd) = updates.into_iter().next().and_then(|u| u.command) {
                        cmds.push(cmd);
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(cmds.len(), 2);
        assert!(matches!(cmds[0], CommandBody::Text { .. }));
        assert!(matches!(cmds[1], CommandBody::Press { .. }));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn session_actor_records_executed_dsl_actions_in_step_history() {
        use skydive_copilot::{ResponseUsage, StreamedTurnItem};
        use skydive_proto::{CommandExecutionResult, CommandTiming, StageTimings};
        use std::sync::Mutex;

        #[derive(Debug)]
        struct CapturingTurnRunner {
            seen_payloads: Mutex<Vec<String>>,
        }

        impl TurnRunner for CapturingTurnRunner {
            fn stream_turn<'a>(
                &'a self,
                prefix: &'a skydive_copilot::ConversationPrefix,
                tail: &'a skydive_copilot::TemporalVisionBundle,
                tx: tokio::sync::mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                let (payload, _) = prefix.build_responses_payload(tail);
                let serialized = payload.to_string();
                let turn_idx = {
                    let mut guard = self.seen_payloads.lock().unwrap();
                    guard.push(serialized);
                    guard.len()
                };
                Box::pin(async move {
                    if turn_idx == 1 {
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Click {
                                button: MouseButton::Left,
                                point: Some(Point::new(67.0, 138.0)),
                            }))
                            .await;
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Text {
                                content: "A12".to_owned(),
                            }))
                            .await;
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Press {
                                key: "enter".to_owned(),
                            }))
                            .await;
                        // Trailing command after text+enter should trigger `[truncated]`.
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Text {
                                content: "ignored".to_owned(),
                            }))
                            .await;
                    } else {
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Done {
                                summary: "done".to_owned(),
                            }))
                            .await;
                    }
                    let _ = tx
                        .send(StreamedTurnItem::Completed {
                            ttft_ms: 10,
                            usage: ResponseUsage::default(),
                            stage_timings: StageTimings::default(),
                        })
                        .await;
                    Ok(())
                })
            }
        }

        let runner = Arc::new(CapturingTurnRunner {
            seen_payloads: Mutex::new(Vec::new()),
        });
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(
            SessionConfig::sidecar("sess-history"),
            server,
            Arc::clone(&runner) as Arc<dyn TurnRunner>,
        );
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "h1".to_owned(),
                submission_id: "h1".to_owned(),
                text: "Jump to A12".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted
        while let Some(ev) = client.recv_event().await {
            if matches!(ev, ServerEvent::TelemetryFrame { .. }) {
                break;
            }
        }

        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 80,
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
        while let Some(ev) = client.recv_event().await {
            if matches!(ev, ServerEvent::TelemetryFrame { .. }) {
                break;
            }
        }

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;

        let payloads = runner.seen_payloads.lock().unwrap();
        assert_eq!(payloads.len(), 3);
        assert!(payloads[1].contains("click left 67,138"));
        assert!(payloads[1].contains("text \\\"A12\\\""));
        assert!(payloads[1].contains("press enter"));
        assert!(payloads[1].contains("[truncated]"));
        assert!(payloads[1].contains("press enter [UNKNOWN]"));
        assert!(payloads[1].contains("unacknowledged"));
        assert!(payloads[2].contains("Do not blindly repeat input"));
    }

    #[tokio::test]
    async fn session_actor_deduplicates_near_identical_clicks_and_non_repeatable_hotkeys() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            // Turn 1: clicks on the same menu button separated by sleeps or overlay labels must collapse to 1.
            vec![
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(182.0, 35.0)),
                },
                CommandBody::Sleep { ms: 150 },
                CommandBody::Label {
                    title: "Format menu".to_owned(),
                    at: Some(Point::new(182.0, 35.0)),
                },
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(183.0, 36.0)),
                },
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: None,
                },
            ],
            // Turn 2: duplicate ctrl+shift+t collapses to 1, while duplicate ctrl+z is preserved.
            vec![
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "shift".to_owned(), "t".to_owned()],
                },
                CommandBody::Sleep { ms: 200 },
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "shift".to_owned(), "t".to_owned()],
                },
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "z".to_owned()],
                },
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "z".to_owned()],
                },
            ],
        ]));
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-dedup"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "d1".to_owned(),
                submission_id: "d1".to_owned(),
                text: "Open Format menu".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        let mut turn1_clicks = 0usize;
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    if matches!(updates[0].command, Some(CommandBody::Click { .. })) {
                        turn1_clicks += 1;
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(
            turn1_clicks, 1,
            "near-identical menu clicks must dedup to 1"
        );

        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 20,
                results: vec![],
            })
            .await
            .unwrap();

        let mut turn2_hotkeys = Vec::new();
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    if let Some(CommandBody::Hotkey { keys }) = &updates[0].command {
                        turn2_hotkeys.push(keys.join("+"));
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(turn2_hotkeys, vec!["ctrl+shift+t", "ctrl+z", "ctrl+z"]);

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_clamps_scroll_and_suppresses_same_turn_done() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            CommandBody::Scroll { dy: 807, dx: -500 },
            CommandBody::Done {
                summary: "premature done after scroll".to_owned(),
            },
        ]]));
        let (mut client, server) = in_memory_pair(16);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-scroll"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "s1".to_owned(),
                submission_id: "s1".to_owned(),
                text: "Scroll down".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("linux".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        let mut cmds = Vec::new();
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    if let Some(cmd) = updates.into_iter().next().and_then(|u| u.command) {
                        cmds.push(cmd);
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0], CommandBody::Scroll { dy: 20, dx: -20 });

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_challenges_first_fail_and_post_navigation_done_in_turn() {
        // Turn 1: premature Fail is challenged in-turn; retry emits a Click instead.
        // Turn 2: navigation-only turn (`ctrl+l`, URL, `enter`).
        // Turn 3: premature Done right after navigation is challenged in-turn; retry emits a Click.
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![CommandBody::Fail {
                reason: "file not found".to_owned(),
            }],
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(100.0, 200.0)),
            }],
            vec![
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "l".to_owned()],
                },
                CommandBody::Text {
                    content: "edge://settings/search".to_owned(),
                },
                CommandBody::Press {
                    key: "enter".to_owned(),
                },
            ],
            vec![CommandBody::Done {
                summary: "opened settings".to_owned(),
            }],
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(500.0, 400.0)),
            }],
        ]));
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-challenge"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "ch1".to_owned(),
                submission_id: "ch1".to_owned(),
                text: "Change Edge search engine".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        // Turn 1: Fail challenged -> Click delivered directly before TelemetryFrame.
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if matches!(updates[0].command, Some(CommandBody::Click { .. }))
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        // Turn 2: navigation-only turn.
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 20,
                results: vec![],
            })
            .await
            .unwrap();
        while let Some(ev) = client.recv_event().await {
            if matches!(ev, ServerEvent::TelemetryFrame { .. }) {
                break;
            }
        }

        // Turn 3: premature Done after navigation is challenged -> Click delivered directly.
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 2,
                settled_in_ms: 20,
                results: vec![],
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if matches!(updates[0].command, Some(CommandBody::Click { .. }))
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn session_actor_challenges_zero_action_done_and_click_before_address_bar_nav() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            // Turn 1 attempt 0: zero-action Done must be challenged in-turn.
            vec![CommandBody::Done {
                summary: "nothing done yet".to_owned(),
            }],
            // Turn 1 attempt 1: model clicks address bar + ctrl+l + URL + enter (still nav-only).
            vec![
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(500.0, 70.0)),
                },
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "l".to_owned()],
                },
                CommandBody::Text {
                    content: "chrome://settings/security".to_owned(),
                },
                CommandBody::Press {
                    key: "enter".to_owned(),
                },
            ],
            // Turn 2 attempt 0: Done right after address-bar nav must still be challenged.
            vec![CommandBody::Done {
                summary: "opened security page".to_owned(),
            }],
            // Turn 2 attempt 1: model clicks the actual toggle.
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(400.0, 500.0)),
            }],
        ]));
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-zero-done"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "z1".to_owned(),
                submission_id: "z1".to_owned(),
                text: "Enable Safe Browsing".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        // Turn 1: zero-action Done challenged -> Click/Hotkey/Text/Press delivered.
        let mut turn1_has_done = false;
        let mut turn1_cmds = 0usize;
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    turn1_cmds += 1;
                    if matches!(updates[0].command, Some(CommandBody::Done { .. })) {
                        turn1_has_done = true;
                    }
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert!(!turn1_has_done);
        assert_eq!(turn1_cmds, 4);

        // Turn 2: Done after click+ctrl+l+url+enter challenged -> Click delivered.
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 20,
                results: vec![],
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::ComputerCommands { ref updates, .. })
                if matches!(updates[0].command, Some(CommandBody::Click { .. }))
        ));
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn session_actor_aligns_per_command_receipts_and_marks_failed_and_skipped_in_history() {
        use skydive_copilot::{ResponseUsage, StreamedTurnItem};
        use skydive_proto::{CommandExecutionResult, CommandTiming, StageTimings};
        use std::sync::Mutex;

        #[derive(Debug)]
        struct ReceiptCapturingRunner {
            seen_payloads: Mutex<Vec<String>>,
        }

        impl TurnRunner for ReceiptCapturingRunner {
            fn stream_turn<'a>(
                &'a self,
                prefix: &'a skydive_copilot::ConversationPrefix,
                tail: &'a skydive_copilot::TemporalVisionBundle,
                tx: tokio::sync::mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                let (payload, _) = prefix.build_responses_payload(tail);
                let turn_idx = {
                    let mut guard = self.seen_payloads.lock().unwrap();
                    guard.push(payload.to_string());
                    guard.len()
                };
                Box::pin(async move {
                    if turn_idx == 1 {
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Click {
                                button: MouseButton::Left,
                                point: Some(Point::new(100.0, 100.0)),
                            }))
                            .await;
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Text {
                                content: "hello".to_owned(),
                            }))
                            .await;
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Hotkey {
                                keys: vec!["ctrl".to_owned(), "s".to_owned()],
                            }))
                            .await;
                    } else {
                        let _ = tx
                            .send(StreamedTurnItem::Command(CommandBody::Done {
                                summary: "recovered".to_owned(),
                            }))
                            .await;
                    }
                    let _ = tx
                        .send(StreamedTurnItem::Completed {
                            ttft_ms: 8,
                            usage: ResponseUsage::default(),
                            stage_timings: StageTimings::default(),
                        })
                        .await;
                    Ok(())
                })
            }
        }

        let runner = Arc::new(ReceiptCapturingRunner {
            seen_payloads: Mutex::new(Vec::new()),
        });
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(
            SessionConfig::sidecar("sess-receipts"),
            server,
            Arc::clone(&runner) as Arc<dyn TurnRunner>,
        );
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "r1".to_owned(),
                submission_id: "r1".to_owned(),
                text: "Type and save".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("linux".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        let mut cmd_ids = Vec::new();
        while let Some(ev) = client.recv_event().await {
            match ev {
                ServerEvent::ComputerCommands { updates, .. } => {
                    cmd_ids.push(updates[0].id.clone());
                }
                ServerEvent::TelemetryFrame { .. } => break,
                _ => {}
            }
        }
        assert_eq!(cmd_ids.len(), 3);

        // A stale receipt must not consume the pending command IDs.
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 0,
                settled_in_ms: 0,
                results: vec![],
            })
            .await
            .unwrap();
        // Command 1 succeeded, Command 2 failed, Command 3 was aborted/omitted -> must be [SKIPPED].
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 42,
                results: vec![
                    CommandExecutionResult {
                        command_id: cmd_ids[0].clone(),
                        ok: true,
                        snapped_point: None,
                        error: None,
                        timing: CommandTiming::default(),
                    },
                    CommandExecutionResult {
                        command_id: cmd_ids[1].clone(),
                        ok: false,
                        snapped_point: None,
                        error: Some("clipboard_write_failed".to_owned()),
                        timing: CommandTiming::default(),
                    },
                ],
            })
            .await
            .unwrap();
        while let Some(ev) = client.recv_event().await {
            if matches!(ev, ServerEvent::TelemetryFrame { .. }) {
                break;
            }
        }

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;

        let payloads = runner.seen_payloads.lock().unwrap();
        assert_eq!(payloads.len(), 3);
        assert!(payloads[1].contains("click left 100,100;"));
        assert!(payloads[1].contains("[FAILED: clipboard_write_failed]"));
        assert!(payloads[1].contains("hotkey ctrl+s [SKIPPED]"));
        assert!(payloads[2].contains("Do not blindly repeat input"));
    }

    #[tokio::test]
    async fn completion_requires_resolving_reported_missing_outputs_even_on_retry() {
        use skydive_copilot::{ResponseUsage, StreamedTurnItem, progress::Checkpoint};
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Debug)]
        struct OutputRunner(AtomicUsize);
        impl TurnRunner for OutputRunner {
            fn stream_turn<'a>(
                &'a self,
                _: &'a skydive_copilot::ConversationPrefix,
                _: &'a skydive_copilot::TemporalVisionBundle,
                tx: tokio::sync::mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                let attempt = self.0.fetch_add(1, Ordering::Relaxed);
                Box::pin(async move {
                    let report = if attempt < 2 {
                        r#"{"remaining":[],"observed":"one file","outputs":[2,1],"barrier":"none"}"#
                    } else {
                        r#"{"remaining":[],"observed":"both files verified","outputs":[2,2],"barrier":"none"}"#
                    };
                    tx.send(StreamedTurnItem::Progress(
                        Checkpoint::parse(report).unwrap(),
                    ))
                    .await
                    .unwrap();
                    tx.send(StreamedTurnItem::Command(CommandBody::Done {
                        summary: "complete".into(),
                    }))
                    .await
                    .unwrap();
                    tx.send(StreamedTurnItem::Completed {
                        ttft_ms: 1,
                        usage: ResponseUsage::default(),
                        stage_timings: skydive_proto::StageTimings::default(),
                    })
                    .await
                    .unwrap();
                    Ok(())
                })
            }
        }
        let (mut client, server) = in_memory_pair(32);
        let actor = SessionActor::new(
            SessionConfig::sidecar("outputs"),
            server,
            Arc::new(OutputRunner(AtomicUsize::new(0))),
        );
        let handle = tokio::spawn(actor.run());
        client.recv_event().await.unwrap();
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "outputs".into(),
                submission_id: "check".into(),
                text: "Verify the two exported files".into(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: None,
                max_steps: Some(50),
            })
            .await
            .unwrap();
        client.recv_event().await.unwrap();
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 1,
                results: vec![],
            })
            .await
            .unwrap();
        assert!(
            matches!(client.recv_event().await,Some(ServerEvent::ComputerCommands{updates,..}) if matches!(updates[0].command,Some(CommandBody::Done{..})))
        );
        client.send_event(ClientEvent::SessionStop).await.unwrap();
        handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn session_actor_does_not_release_challenged_done_on_empty_retry() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            // Attempt 0: zero-action Done is challenged.
            vec![CommandBody::Done {
                summary: "premature".to_owned(),
            }],
            // Attempt 1: empty retry must NOT release the held Done.
            vec![],
        ]));
        let (mut client, server) = in_memory_pair(16);
        let actor = SessionActor::new(SessionConfig::sidecar("sess-no-fallback"), server, runner);
        let handle = tokio::spawn(actor.run());

        let _ = client.recv_event().await; // SessionCreated
        client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: "nf1".to_owned(),
                submission_id: "nf1".to_owned(),
                text: "Do work".to_owned(),
                mode: ExecutionMode::Act,
                steer: false,
                partial: false,
                target_os: Some("windows".to_owned()),
                max_steps: None,
            })
            .await
            .unwrap();
        let _ = client.recv_event().await; // InputAccepted

        // Must go straight to TelemetryFrame without emitting Done.
        assert!(matches!(
            client.recv_event().await,
            Some(ServerEvent::TelemetryFrame { .. })
        ));

        client.send_event(ClientEvent::SessionStop).await.unwrap();
        let _ = handle.await;
    }
}
