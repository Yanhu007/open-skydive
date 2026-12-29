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
pub use session::{SessionActor, SessionConfig, SessionMetrics, TurnPolicy, TurnProfile};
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
                visual_control: false,
                target_os: None,
                desktop_state: None,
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
                visual_control: false,
                target_os: None,
                desktop_state: None,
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
        let Some(ServerEvent::ComputerInspectStarted { id, .. }) = client.recv_event().await else {
            panic!("steering a visual turn requires a new observation");
        };
        client
            .send_event(ClientEvent::ComputerInspectResult {
                id,
                frontmost_app: "Excel".into(),
                window_bounds: skydive_proto::RectPx::default(),
                focused_element: None,
                interactive_nodes: vec![],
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

        // Late results must not consume the replacement batch's history or start a turn.
        client
            .send_event(ClientEvent::ComputerCommandResults {
                batch_seq: 1,
                settled_in_ms: 10,
                results: vec![],
            })
            .await
            .unwrap();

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
                visual_control: false,
                target_os: None,
                desktop_state: None,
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
                    tracked_target: None,
                    drag_feedback: None,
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
                    tracked_target: None,
                    drag_feedback: None,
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
                visual_control: false,
                target_os: None,
                desktop_state: None,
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
                visual_control: false,
                target_os: None,
                desktop_state: Some("frontmost=Browser | visible_windows=Editor, Calendar".into()),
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

    mod preemption {
        use std::time::Duration;

        use skydive_copilot::{
            ConversationPrefix, DEFAULT_COPILOT_MODEL, StreamedTurnItem, TemporalVisionBundle,
        };
        use skydive_proto::{DragFeedback, ReasoningEffort, RectPx};
        use skydive_transport::ClientTransport;
        use tokio::sync::{mpsc, oneshot};
        use tokio::time::timeout;

        use super::*;

        #[derive(Debug)]
        struct GatedTurn {
            model: String,
            effort: ReasoningEffort,
            observation: TemporalVisionBundle,
            commands: mpsc::Sender<StreamedTurnItem>,
            release: oneshot::Sender<()>,
        }

        impl GatedTurn {
            async fn emit(&self, command: CommandBody) {
                self.commands
                    .send(StreamedTurnItem::Command(command))
                    .await
                    .unwrap();
            }

            fn finish(self) {
                self.release.send(()).unwrap();
            }
        }

        #[derive(Debug)]
        struct GatedRunner(mpsc::UnboundedSender<GatedTurn>);

        impl TurnRunner for GatedRunner {
            fn fast_watch_model(&self) -> Option<&str> {
                Some("gpt-6-sol")
            }

            fn stream_turn<'a>(
                &'a self,
                prefix: &'a ConversationPrefix,
                tail: &'a TemporalVisionBundle,
                commands: mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                Box::pin(async move {
                    let (release, gate) = oneshot::channel();
                    self.0
                        .send(GatedTurn {
                            model: prefix.model().to_owned(),
                            effort: prefix.reasoning_effort(),
                            observation: tail.clone(),
                            commands,
                            release,
                        })
                        .unwrap();
                    gate.await.unwrap();
                    Ok(())
                })
            }
        }

        fn frame(capture_ntp_ms: u64, frame_generation: u64) -> ScreenFramePayload {
            ScreenFramePayload {
                capture_ntp_ms,
                frame_generation,
                display_id: 0,
                width: 160,
                height: 90,
                dirty_grid_256bit: [0; 32],
                webp_bytes: Bytes::from_static(b"image"),
            }
        }

        fn preview(capture_ntp_ms: u64, speech_onset: bool) -> skydive_proto::ContextFrame {
            skydive_proto::ContextFrame {
                frame: frame(capture_ntp_ms, 1),
                speech_onset,
            }
        }

        fn voice_input(steer: bool) -> ClientEvent {
            ClientEvent::InputTextAppend {
                client_event_id: format!("voice-{steer}"),
                submission_id: String::new(),
                text: if steer {
                    "Use the next field"
                } else {
                    "Find the search bar"
                }
                .to_owned(),
                mode: ExecutionMode::Act,
                steer,
                partial: false,
                visual_control: false,
                target_os: None,
                desktop_state: None,
                max_steps: None,
            }
        }

        async fn start_watch_test(
            visual: bool,
            policy: TurnProfile,
        ) -> (
            ClientTransport,
            mpsc::UnboundedReceiver<GatedTurn>,
            tokio::task::JoinHandle<SessionMetrics>,
        ) {
            let (runner, turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let mut config = SessionConfig::sidecar("watch").with_instant_router(false);
            // These synthetic peer timestamps start at 20, not the host's Unix time.
            config.server_mode = skydive_proto::ServerMode::Remote;
            config.model = DEFAULT_COPILOT_MODEL.into();
            let actor = SessionActor::new(config, server, Arc::new(GatedRunner(runner)))
                .with_turn_profile(policy);
            let task = tokio::spawn(async move {
                let mut metrics = SessionMetrics::default();
                actor.run_with_metrics(&mut metrics).await.unwrap();
                metrics
            });
            let _ = client.recv_event().await;
            client.push_observation(frame(20, 1), vec![preview(10, false)]);
            let mut input = voice_input(false);
            if let ClientEvent::InputTextAppend { visual_control, .. } = &mut input {
                *visual_control = visual;
            }
            client.send_event(input).await.unwrap();
            let _ = client.recv_event().await;
            (client, turns, task)
        }

        async fn finish_one(
            client: &mut ClientTransport,
            turn: GatedTurn,
            expected: CommandBody,
            at: u64,
        ) {
            finish_with_observation(
                client,
                turn,
                expected,
                frame(at, 1),
                vec![preview(at - 10, false)],
                None,
            )
            .await;
        }

        async fn finish_with_observation(
            client: &mut ClientTransport,
            turn: GatedTurn,
            expected: CommandBody,
            current: ScreenFramePayload,
            context: Vec<skydive_proto::ContextFrame>,
            drag_feedback: Option<DragFeedback>,
        ) {
            let Some(ServerEvent::ComputerCommands { batch_seq, updates }) =
                client.recv_event().await
            else {
                panic!("expected one command")
            };
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].command, Some(expected));
            if matches!(updates[0].command, Some(CommandBody::Inspect)) {
                client
                    .send_event(ClientEvent::ComputerInspectResult {
                        id: updates[0].id.clone(),
                        frontmost_app: "Document".into(),
                        window_bounds: RectPx::default(),
                        focused_element: None,
                        interactive_nodes: vec![],
                    })
                    .await
                    .unwrap();
            }
            turn.commands
                .send(StreamedTurnItem::Completed {
                    ttft_ms: 8,
                    usage: skydive_copilot::ResponseUsage::default(),
                    stage_timings: skydive_proto::StageTimings::default(),
                })
                .await
                .unwrap();
            turn.finish();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::TelemetryFrame { .. })
            ));
            client.push_observation(current, context);
            client
                .send_event(ClientEvent::ComputerCommandResults {
                    batch_seq,
                    settled_in_ms: 20,
                    results: vec![skydive_proto::CommandExecutionResult {
                        command_id: updates[0].id.clone(),
                        ok: true,
                        error: None,
                        snapped_point: None,
                        tracked_target: None,
                        drag_feedback,
                        timing: skydive_proto::CommandTiming::default(),
                    }],
                })
                .await
                .unwrap();
        }

        async fn reply_to_refresh(client: &mut ClientTransport, at: u64) {
            let Some(ServerEvent::ComputerInspectStarted { id, .. }) = client.recv_event().await
            else {
                panic!("expected a new observation, not input or a replay")
            };
            client.push_screen_frame(frame(at, 1));
            client
                .send_event(ClientEvent::ComputerInspectResult {
                    id,
                    frontmost_app: "Editor".into(),
                    window_bounds: RectPx::default(),
                    focused_element: None,
                    interactive_nodes: vec![],
                })
                .await
                .unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn visual_wait_trims_only_a_superseded_keyframe() {
            for (age, speech, repeated, trim) in [
                (4_000, false, false, true),
                (3_000, false, false, false),
                (4_000, true, false, false),
                (4_000, false, true, false),
            ] {
                let (mut client, mut turns, task) =
                    start_watch_test(true, TurnProfile::Standard).await;
                let first = turns.recv().await.unwrap();
                let wait = CommandBody::Sleep { ms: 150 };
                first.emit(wait.clone()).await;
                let mut current = frame(20 + age, 1);
                current.webp_bytes = Bytes::from_static(b"current");
                let mut earlier = preview(age - 2_000, speech);
                earlier.frame.webp_bytes = Bytes::from_static(b"first");
                let mut later = preview(age - 1_000, false);
                later.frame.webp_bytes = if repeated {
                    earlier.frame.webp_bytes.clone()
                } else {
                    Bytes::from_static(b"second")
                };
                finish_with_observation(
                    &mut client,
                    first,
                    wait,
                    current,
                    vec![earlier, later],
                    None,
                )
                .await;
                let next = turns.recv().await.unwrap();
                assert_eq!(next.observation.curr_screen_webp, b"current"[..]);
                assert_eq!(next.observation.context_frames.len(), 2);
                assert_eq!(next.observation.prev_keyframe_webp.is_none(), trim);
                assert_eq!(next.observation.prev_capture_ntp_ms.is_none(), trim);
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                let metrics = task.await.unwrap();
                assert_eq!(metrics.omitted_keyframes, usize::from(trim));
                assert_eq!(metrics.images, if trim { 5 } else { 6 });
            }
        }

        #[tokio::test(start_paused = true)]
        async fn visual_motion_expires_once_without_reusing_a_remote_clock() {
            let (mut client, mut turns, task) = start_watch_test(true, TurnProfile::Standard).await;
            let mut first = turns.recv().await.unwrap();
            assert!(
                timeout(Duration::from_millis(7_999), client.recv_event())
                    .await
                    .is_err()
            );
            timeout(Duration::from_millis(10), reply_to_refresh(&mut client, 40))
                .await
                .unwrap();
            first.release.closed().await;
            assert!(first.commands.is_closed());
            let mut replacement = turns.recv().await.unwrap();
            assert_eq!(replacement.observation.capture_ntp_ms, 40);
            assert!(replacement.observation.inspect_summary.is_some());
            assert!(
                timeout(Duration::from_millis(7_999), client.recv_event())
                    .await
                    .is_err()
            );
            assert!(matches!(
                timeout(Duration::from_millis(10), client.recv_event()).await.unwrap(),
                Some(ServerEvent::Error { code, reason, .. })
                    if code == "stale_observation" && reason == "motion_refresh_exhausted"
            ));
            replacement.release.closed().await;
            assert!(replacement.commands.is_closed());
            assert!(turns.try_recv().is_err());
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            let metrics = task.await.unwrap();
            assert_eq!((metrics.requests, metrics.motion_refreshes), (2, 1));
            assert_eq!(metrics.motion_refresh_timeouts, 1);
        }

        #[tokio::test(start_paused = true)]
        async fn expired_sidecar_motion_is_refreshed_before_calling_the_model() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("expired").with_instant_router(false),
                server,
                Arc::new(GatedRunner(runner)),
            )
            .with_turn_profile(TurnProfile::Standard);
            let task = tokio::spawn(actor.run());
            let _ = client.recv_event().await;
            let mut input = voice_input(false);
            if let ClientEvent::InputTextAppend { visual_control, .. } = &mut input {
                *visual_control = true;
            }
            client.push_observation(frame(20, 1), vec![preview(10, false)]);
            client.send_event(input).await.unwrap();
            let _ = client.recv_event().await;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            let at = u64::try_from(now.as_millis()).unwrap();
            timeout(Duration::from_millis(10), reply_to_refresh(&mut client, at))
                .await
                .unwrap();
            let first = turns.recv().await.unwrap();
            assert_eq!(first.observation.capture_ntp_ms, at);
            assert!(first.observation.inspect_summary.is_some());
            let press = CommandBody::Press { key: "Tab".into() };
            first.emit(press.clone()).await;
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::ComputerCommands { updates, .. })
                    if updates[0].command.as_ref() == Some(&press)
            ));
            assert!(
                timeout(Duration::from_secs(10), client.recv_event())
                    .await
                    .is_err()
            );
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            task.await.unwrap().unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn only_a_visual_wait_can_delegate_one_non_activating_step() {
            for visual in [true, false] {
                let (mut client, mut turns, task) =
                    start_watch_test(visual, TurnProfile::Standard).await;
                let first = turns.recv().await.unwrap();
                assert_eq!(first.model, DEFAULT_COPILOT_MODEL);
                assert_eq!(first.observation.prewarm_watch, visual);
                let wait = CommandBody::Sleep { ms: 150 };
                first.emit(wait.clone()).await;
                if visual {
                    first.emit(wait.clone()).await;
                }
                finish_one(&mut client, first, wait.clone(), 40).await;
                let second = turns.recv().await.unwrap();
                assert_eq!(second.observation.fast_watch, visual);
                assert_eq!(
                    second.model,
                    if visual {
                        "gpt-6-sol"
                    } else {
                        DEFAULT_COPILOT_MODEL
                    }
                );
                second.emit(wait.clone()).await;
                if visual {
                    assert_eq!(second.effort, ReasoningEffort::Minimal);
                    second.emit(CommandBody::Press { key: "Tab".into() }).await;
                }
                finish_one(&mut client, second, wait, 60).await;
                let third = turns.recv().await.unwrap();
                assert_eq!(third.model, DEFAULT_COPILOT_MODEL);
                assert_eq!(third.effort, ReasoningEffort::Low);
                assert_eq!(third.observation.capture_ntp_ms, 60);
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                let metrics = task.await.unwrap();
                assert_eq!(
                    (
                        metrics.requests,
                        metrics.fast_watches,
                        metrics.coalesced_waits
                    ),
                    (3, usize::from(visual), usize::from(visual))
                );
            }
        }

        #[tokio::test(start_paused = true)]
        async fn watcher_timeout_inspect_and_forbidden_input_require_a_fresh_primary_decision() {
            for action in [
                None,
                Some(CommandBody::Inspect),
                Some(CommandBody::Press {
                    key: "Space".into(),
                }),
                Some(CommandBody::Done {
                    summary: "unverified".into(),
                }),
            ] {
                let (mut client, mut turns, task) =
                    start_watch_test(true, TurnProfile::Standard).await;
                let first = turns.recv().await.unwrap();
                let wait = CommandBody::Sleep { ms: 150 };
                first.emit(wait.clone()).await;
                finish_one(&mut client, first, wait, 40).await;
                let mut watch = turns.recv().await.unwrap();
                assert!(watch.observation.fast_watch);
                if let Some(action) = action {
                    watch.emit(action).await;
                } else {
                    assert!(
                        timeout(Duration::from_millis(2499), client.recv_event())
                            .await
                            .is_err()
                    );
                }
                timeout(Duration::from_millis(10), reply_to_refresh(&mut client, 60))
                    .await
                    .unwrap();
                watch.release.closed().await;
                assert!(watch.commands.is_closed());
                let next = turns.recv().await.unwrap();
                assert_eq!(next.model, DEFAULT_COPILOT_MODEL);
                assert_eq!(next.observation.capture_ntp_ms, 60);
                assert!(next.observation.inspect_summary.is_some());
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                let metrics = task.await.unwrap();
                assert_eq!(
                    (metrics.fast_watches, metrics.fast_handoffs, metrics.retries),
                    (1, 1, 0)
                );
            }
        }

        #[tokio::test(start_paused = true)]
        async fn slow_watches_stop_consuming_the_goal_budget() {
            let (mut client, mut turns, task) = start_watch_test(true, TurnProfile::Standard).await;
            let wait = CommandBody::Sleep { ms: 150 };
            for at in [40, 100] {
                let primary = turns.recv().await.unwrap();
                primary.emit(wait.clone()).await;
                finish_one(&mut client, primary, wait.clone(), at).await;
                let mut watch = turns.recv().await.unwrap();
                assert!(watch.observation.fast_watch);
                timeout(
                    Duration::from_secs(3),
                    reply_to_refresh(&mut client, at + 20),
                )
                .await
                .unwrap();
                watch.release.closed().await;
                let repair = turns.recv().await.unwrap();
                assert!(repair.observation.inspect_summary.is_some());
                repair.emit(wait.clone()).await;
                finish_one(&mut client, repair, wait.clone(), at + 40).await;
            }
            let idle = turns.recv().await.unwrap();
            assert!(!idle.observation.prewarm_watch);
            idle.emit(wait.clone()).await;
            finish_one(&mut client, idle, wait, 160).await;
            let mut skipped = turns.recv().await.unwrap();
            assert_eq!(skipped.model, DEFAULT_COPILOT_MODEL);
            assert!(!skipped.observation.prewarm_watch);

            let mut input = voice_input(false);
            if let ClientEvent::InputTextAppend { visual_control, .. } = &mut input {
                *visual_control = true;
            }
            client.push_screen_frame(frame(180, 1));
            client.send_event(input).await.unwrap();
            skipped.release.closed().await;
            let new_goal = turns.recv().await.unwrap();
            assert!(new_goal.observation.prewarm_watch);
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            let metrics = task.await.unwrap();
            assert_eq!(
                (
                    metrics.fast_watches,
                    metrics.fast_timeouts,
                    metrics.fast_skipped
                ),
                (2, 2, 1)
            );
        }

        #[tokio::test(start_paused = true)]
        async fn visual_recovery_keeps_the_guard_and_rejects_an_old_frame() {
            for at in [20, 40] {
                let (mut client, mut turns, task) =
                    start_watch_test(true, TurnProfile::Standard).await;
                let first = turns.recv().await.unwrap();
                first.finish();
                reply_to_refresh(&mut client, at).await;
                if at == 20 {
                    assert!(
                        matches!(client.recv_event().await, Some(ServerEvent::Error { code, .. }) if code == "stale_observation")
                    );
                    assert!(turns.try_recv().is_err());
                } else {
                    let next = turns.recv().await.unwrap();
                    assert_eq!(next.effort, ReasoningEffort::Medium);
                    assert_eq!(next.model, DEFAULT_COPILOT_MODEL);
                    assert_eq!(next.observation.capture_ntp_ms, at);
                    assert!(
                        next.observation
                            .inspect_summary
                            .as_ref()
                            .unwrap()
                            .contains("no valid DSL commands")
                    );
                    next.emit(CommandBody::Press { key: "Tab".into() }).await;
                    assert!(matches!(client.recv_event().await,
                        Some(ServerEvent::ComputerCommands { updates, .. }) if updates[0].input_video_capture_ntp_ms == at));
                    next.finish();
                }
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                let metrics = task.await.unwrap();
                assert_eq!(metrics.fresh_retries, 1);
                assert_eq!(metrics.retries, usize::from(at != 20));
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_read_requested_by_the_verifier_continues_the_same_check() {
            for (policy, visual, read) in [
                (TurnProfile::Adaptive, false, CommandBody::Sleep { ms: 150 }),
                (
                    TurnProfile::SelectiveVerification,
                    false,
                    CommandBody::Inspect,
                ),
                (TurnProfile::Adaptive, true, CommandBody::Sleep { ms: 150 }),
            ] {
                let (mut client, mut turns, task) = start_watch_test(visual, policy).await;
                let action = turns.recv().await.unwrap();
                let edit = CommandBody::Text {
                    content: "Note".into(),
                };
                action.emit(edit.clone()).await;
                finish_one(&mut client, action, edit, 40).await;
                let done = CommandBody::Done {
                    summary: "Saved".into(),
                };
                let first = turns.recv().await.unwrap();
                first.emit(done.clone()).await;
                first.finish();
                if visual {
                    reply_to_refresh(&mut client, 60).await;
                }
                let check = turns.recv().await.unwrap();
                assert_eq!(check.effort, ReasoningEffort::Medium);
                check.emit(read.clone()).await;
                if !visual && matches!(read, CommandBody::Sleep { .. }) {
                    check.emit(done.clone()).await;
                }
                finish_with_observation(
                    &mut client,
                    check,
                    read.clone(),
                    frame(80, 1),
                    vec![],
                    None,
                )
                .await;
                let result = turns.recv().await.unwrap();
                assert_eq!(result.effort, ReasoningEffort::Medium);
                assert!(!result.observation.fast_watch);
                let context = result.observation.inspect_summary.as_deref().unwrap();
                assert!(context.contains("Verify the result"));
                if read == CommandBody::Inspect {
                    assert!(context.contains("Document"));
                }
                result.emit(done.clone()).await;
                assert!(matches!(
                    timeout(Duration::from_secs(1), client.recv_event()).await.unwrap(),
                    Some(ServerEvent::ComputerCommands { updates, .. })
                        if updates[0].command.as_ref() == Some(&done)
                            && updates[0].input_video_capture_ntp_ms == 80
                ));
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                let counts = task.await.unwrap();
                assert_eq!((counts.requests, counts.verification_challenges), (4, 1));
                assert_eq!(counts.verification_followups, 1);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_review_cannot_carry_over_stale_evidence_or_another_edit() {
            for (at, generation, another_command) in [
                (40, 1, None),
                (60, 2, None),
                (60, 1, Some(CommandBody::Press { key: "Tab".into() })),
                (60, 1, Some(CommandBody::Sleep { ms: 150 })),
            ] {
                let (mut client, mut turns, task) =
                    start_watch_test(false, TurnProfile::Adaptive).await;
                let action = turns.recv().await.unwrap();
                let edit = CommandBody::Press { key: "Tab".into() };
                action.emit(edit.clone()).await;
                finish_one(&mut client, action, edit, 40).await;
                let done = CommandBody::Done {
                    summary: "Ready".into(),
                };
                let first = turns.recv().await.unwrap();
                first.emit(done.clone()).await;
                first.finish();
                let check = turns.recv().await.unwrap();
                let wait = CommandBody::Sleep { ms: 150 };
                check.emit(wait.clone()).await;
                finish_with_observation(
                    &mut client,
                    check,
                    wait,
                    frame(at, generation),
                    vec![],
                    None,
                )
                .await;
                if let Some(command) = another_command {
                    let correction = turns.recv().await.unwrap();
                    correction.emit(command.clone()).await;
                    finish_one(&mut client, correction, command, 80).await;
                }
                let next = turns.recv().await.unwrap();
                next.emit(done).await;
                next.finish();
                let recheck = timeout(Duration::from_secs(1), turns.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(recheck.effort, ReasoningEffort::Medium);
                assert!(
                    recheck
                        .observation
                        .inspect_summary
                        .unwrap()
                        .contains("Verify the result")
                );
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                assert_eq!(task.await.unwrap().verification_challenges, 2);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn pending_verification_and_interrupted_watches_stay_with_the_primary() {
            for verify in [true, false] {
                let (mut client, mut turns, task) =
                    start_watch_test(true, TurnProfile::SelectiveVerification).await;
                if verify {
                    let edit = turns.recv().await.unwrap();
                    let cmd = CommandBody::Press { key: "Tab".into() };
                    edit.emit(cmd.clone()).await;
                    finish_one(&mut client, edit, cmd, 40).await;
                }
                let idle = turns.recv().await.unwrap();
                let wait = CommandBody::Sleep { ms: 150 };
                idle.emit(wait.clone()).await;
                finish_one(&mut client, idle, wait, 60).await;
                let mut next = turns.recv().await.unwrap();
                assert_eq!(next.observation.fast_watch, !verify);
                if verify {
                    next.emit(CommandBody::Done {
                        summary: "done".into(),
                    })
                    .await;
                    next.finish();
                } else {
                    client.send_event(ClientEvent::SessionPause).await.unwrap();
                    assert!(
                        matches!(client.recv_event().await, Some(ServerEvent::ComputerCommands { updates, .. }) if updates[0].op == CommandUpdateOp::Cancelled)
                    );
                    next.release.closed().await;
                    assert!(next.commands.is_closed());
                    client.send_event(ClientEvent::SessionResume).await.unwrap();
                }
                reply_to_refresh(&mut client, 80).await;
                let primary = turns.recv().await.unwrap();
                assert_eq!(primary.model, DEFAULT_COPILOT_MODEL);
                assert_eq!(
                    primary
                        .observation
                        .inspect_summary
                        .unwrap()
                        .contains("Verify the result"),
                    verify
                );
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                task.await.unwrap();
            }
        }

        #[derive(Debug)]
        struct FrameProbe(mpsc::UnboundedSender<TemporalVisionBundle>);
        impl TurnRunner for FrameProbe {
            fn stream_turn<'a>(
                &'a self,
                _: &'a ConversationPrefix,
                tail: &'a TemporalVisionBundle,
                commands: mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                Box::pin(async move {
                    self.0.send(tail.clone()).unwrap();
                    commands.closed().await;
                    Ok(())
                })
            }
        }

        #[tokio::test]
        async fn single_frame_ablation_only_drops_motion_without_speech() {
            for (policy, speech_onset, count) in [
                (TurnProfile::CurrentFrame, false, 0),
                (TurnProfile::CurrentFrame, true, 1),
                (TurnProfile::Adaptive, false, 1),
            ] {
                let (probe, mut observed) = mpsc::unbounded_channel();
                let (client, server) = in_memory_pair(8);
                let actor = SessionActor::new(
                    SessionConfig::sidecar("frames").with_instant_router(false),
                    server,
                    Arc::new(FrameProbe(probe)),
                )
                .with_turn_profile(policy);
                let task = tokio::spawn(actor.run());
                client.push_observation(frame(20, 1), vec![preview(10, speech_onset)]);
                client.send_event(voice_input(false)).await.unwrap();
                let tail = timeout(Duration::from_secs(1), observed.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(tail.context_frames.len(), count);
                assert!(!tail.curr_screen_webp.is_empty());
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                task.await.unwrap().unwrap();
            }
        }

        #[tokio::test]
        async fn remote_turns_receive_only_their_matching_visual_evidence() {
            use skydive_proto::CursorCropPayload;
            let (probe, mut observed) = mpsc::unbounded_channel();
            let router = build_router(Arc::new(FrameProbe(probe)));
            let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/v1/skylink", socket.local_addr().unwrap());
            let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
            let crop = CursorCropPayload {
                capture_ntp_ms: 20,
                center_x: 10,
                center_y: 10,
                crop_px: 16,
                webp_bytes: Bytes::from_static(b"crop"),
            };
            timeout(Duration::from_secs(3), async {
                let mut client = skydive_transport::connect_remote_skylink(&url)
                    .await
                    .unwrap();
                let _ = client.recv_event().await;
                client.push_cursor_crop(crop.clone());
                client.push_observation(frame(20, 1), vec![preview(10, true), preview(15, false)]);
                client
                    .send_event(ClientEvent::AnnotationsClear)
                    .await
                    .unwrap();
                client.send_event(voice_input(false)).await.unwrap();
                let first = observed.recv().await.unwrap();
                assert_eq!(first.context_frames.len(), 2);
                assert!(first.context_frames[0].speech_onset);
                assert_eq!(first.context_frames[1].frame.capture_ntp_ms, 15);
                assert_eq!(first.cursor_crop_2x_webp, Some(crop.webp_bytes.clone()));
                client.send_event(voice_input(true)).await.unwrap();
                let id = loop {
                    if let ServerEvent::ComputerInspectStarted { id, .. } =
                        client.recv_event().await.unwrap()
                    {
                        break id;
                    }
                };
                client.push_cursor_crop(crop);
                client.push_screen_frame(frame(50, 2));
                client
                    .send_event(ClientEvent::ComputerInspectResult {
                        id,
                        frontmost_app: "Editor".into(),
                        window_bounds: RectPx::default(),
                        focused_element: None,
                        interactive_nodes: vec![],
                    })
                    .await
                    .unwrap();
                let next = observed.recv().await.unwrap();
                assert!(!next.curr_screen_webp.is_empty());
                assert!(next.prev_keyframe_webp.is_none());
                assert!(next.context_frames.is_empty());
                assert!(next.cursor_crop_2x_webp.is_none());
                client.send_event(ClientEvent::SessionStop).await.unwrap();
            })
            .await
            .expect("remote observations must precede the event that opens their turn");
            server.abort();
        }

        #[tokio::test(start_paused = true)]
        async fn adaptive_motion_refresh_replaces_a_stalled_decision_only_once() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("motion").with_instant_router(false),
                server,
                Arc::new(GatedRunner(runner)),
            )
            .with_turn_profile(TurnProfile::Adaptive);
            let task = tokio::spawn(async move {
                let mut metrics = SessionMetrics::default();
                actor.run_with_metrics(&mut metrics).await.unwrap();
                metrics
            });
            timeout(Duration::from_secs(60), async {
                let _ = client.recv_event().await;
                client.push_observation(frame(20, 1), vec![preview(10, false)]);
                client.send_event(voice_input(false)).await.unwrap();
                let _ = client.recv_event().await;
                let mut first = turns.recv().await.unwrap();
                let Some(ServerEvent::ComputerInspectStarted { id, .. }) =
                    timeout(Duration::from_secs(15), client.recv_event())
                        .await
                        .unwrap()
                else {
                    panic!("a stalled decision must request fresh evidence, not claim completion");
                };
                first.release.closed().await;
                assert!(first.commands.is_closed());
                assert!(turns.try_recv().is_err());
                let mut fresh = frame(40, 1);
                fresh.webp_bytes = Bytes::from_static(b"changed");
                client.push_observation(fresh, vec![preview(30, false)]);
                client
                    .send_event(ClientEvent::ComputerInspectResult {
                        id,
                        frontmost_app: "Editor".into(),
                        window_bounds: RectPx::default(),
                        focused_element: None,
                        interactive_nodes: vec![],
                    })
                    .await
                    .unwrap();
                let next = turns.recv().await.unwrap();
                assert_eq!(next.observation.curr_screen_webp, b"changed"[..]);
                tokio::time::advance(Duration::from_secs(30)).await;
                next.commands
                    .send(StreamedTurnItem::Command(CommandBody::Press {
                        key: "Tab".into(),
                    }))
                    .await
                    .unwrap();
                assert!(matches!(
                    client.recv_event().await,
                    Some(ServerEvent::ComputerCommands { batch_seq: 2, updates })
                        if updates[0].input_video_capture_ntp_ms == 40
                ));
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                let metrics = task.await.unwrap();
                assert_eq!((metrics.requests, metrics.motion_refreshes), (2, 1));
                assert_eq!(metrics.completed, 0);
            })
            .await
            .unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn motion_refresh_preserves_standard_static_speech_and_dispatched_turns() {
            for (policy, context, dispatch) in [
                (TurnProfile::Standard, vec![preview(10, false)], false),
                (TurnProfile::Adaptive, vec![], false),
                (
                    TurnProfile::Adaptive,
                    vec![preview(10, true), preview(15, false)],
                    false,
                ),
                (TurnProfile::Adaptive, vec![preview(10, false)], true),
            ] {
                let (runner, mut turns) = mpsc::unbounded_channel();
                let (mut client, server) = in_memory_pair(16);
                let actor = SessionActor::new(
                    SessionConfig::sidecar("motion").with_instant_router(false),
                    server,
                    Arc::new(GatedRunner(runner)),
                )
                .with_turn_profile(policy);
                let task = tokio::spawn(actor.run());
                let _ = client.recv_event().await;
                client.push_observation(frame(20, 1), context);
                client.send_event(voice_input(false)).await.unwrap();
                let _ = client.recv_event().await;
                let first = turns.recv().await.unwrap();
                if dispatch {
                    first
                        .commands
                        .send(StreamedTurnItem::Command(CommandBody::Press {
                            key: "Tab".into(),
                        }))
                        .await
                        .unwrap();
                    assert!(matches!(
                        client.recv_event().await,
                        Some(ServerEvent::ComputerCommands { .. })
                    ));
                }
                assert!(
                    timeout(Duration::from_secs(30), client.recv_event())
                        .await
                        .is_err()
                );
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                task.await.unwrap().unwrap();
            }
        }

        #[tokio::test(start_paused = true)]
        async fn track_is_a_boundary_and_only_a_matching_observation_gets_motion() {
            use skydive_proto::{CommandExecutionResult, TrackedTarget};
            for sensor_time in [40, 41] {
                let (mut client, mut turns, task) =
                    start_watch_test(true, TurnProfile::Standard).await;
                let mut first = turns.recv().await.unwrap();
                assert!(first.observation.visual_control);
                assert!(first.observation.tracked_target.is_none());
                for cmd in [
                    CommandBody::Track {
                        point: Point::new(240.0, 500.0),
                    },
                    CommandBody::Click {
                        button: MouseButton::Left,
                        point: None,
                    },
                ] {
                    first.emit(cmd).await;
                }
                let Some(ServerEvent::ComputerCommands { batch_seq, updates }) =
                    client.recv_event().await
                else {
                    panic!("expected a track command")
                };
                assert!(matches!(
                    updates[0].command,
                    Some(CommandBody::Track { .. })
                ));
                assert!(matches!(
                    timeout(Duration::from_secs(1), client.recv_event())
                        .await
                        .unwrap(),
                    Some(ServerEvent::TelemetryFrame { .. })
                ));
                first.release.closed().await;
                client.push_screen_frame(frame(40, 1));
                let measured = TrackedTarget {
                    capture_ntp_ms: sensor_time,
                    frame_generation: 1,
                    display_id: 0,
                    point: Point::new(430.0, 500.0),
                    velocity: Point::new(120.0, 0.0),
                    stationary_ms: None,
                };
                client
                    .send_event(ClientEvent::ComputerCommandResults {
                        batch_seq,
                        settled_in_ms: 20,
                        results: vec![CommandExecutionResult {
                            command_id: updates[0].id.clone(),
                            ok: true,
                            error: None,
                            snapped_point: None,
                            tracked_target: Some(measured),
                            drag_feedback: None,
                            timing: skydive_proto::CommandTiming::default(),
                        }],
                    })
                    .await
                    .unwrap();
                let next = turns.recv().await.unwrap();
                assert_eq!(
                    next.observation.tracked_target,
                    (sensor_time == 40).then_some(measured)
                );
                assert_eq!(
                    next.observation.visual_warning,
                    (sensor_time != 40).then_some(skydive_copilot::VisualWarning::TrackLost)
                );
                let lost = if sensor_time == 40 {
                    let wait = CommandBody::Sleep { ms: 150 };
                    next.emit(wait.clone()).await;
                    finish_one(&mut client, next, wait, 60).await;
                    let turn = turns.recv().await.unwrap();
                    assert_eq!(turn.observation.context_frames.len(), 1);
                    turn
                } else {
                    next
                };
                assert_eq!(
                    lost.observation.visual_warning,
                    Some(skydive_copilot::VisualWarning::TrackLost)
                );
                assert_eq!(lost.model, DEFAULT_COPILOT_MODEL);
                assert!(lost.observation.tracked_target.is_none());
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                assert_eq!(task.await.unwrap().track_losses, 1);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn visual_gestures_require_a_new_decision_without_splitting_held_input() {
            let drag = "drag 150,340 330,390";
            let next = "drag 330,390 530,490";
            let separate = "drag 610,380 750,410";
            for (lines, accepted) in [
                (vec![drag, "press Tab"], 1),
                (vec![drag, next, "hold S", "release"], 1),
                (vec![drag, "drag 245,220 245,480"], 1),
                (vec![drag, separate, "drag 820,500 910,530"], 2),
                (vec!["press Space", drag], 1),
                (vec!["hold W", "sleep 80", "release", drag], 3),
                (vec![drag, "hold A", "sleep 80", "release", next], 4),
                (vec!["hold Shift", drag, "release"], 3),
            ] {
                let commands: Vec<_> = lines
                    .iter()
                    .map(|line| skydive_proto::parse_dsl_line(line).unwrap().unwrap())
                    .collect();
                for enabled in [false, true] {
                    let (mut client, server) = in_memory_pair(16);
                    let runner = ScriptedTurnRunner::new(vec![commands.clone()]);
                    let task = tokio::spawn(
                        SessionActor::new(
                            SessionConfig::sidecar("position").with_instant_router(false),
                            server,
                            Arc::new(runner),
                        )
                        .run(),
                    );
                    let _ = client.recv_event().await;
                    client.push_screen_frame(frame(10, 1));
                    let mut input = voice_input(false);
                    if let ClientEvent::InputTextAppend { visual_control, .. } = &mut input {
                        *visual_control = enabled;
                    }
                    client.send_event(input).await.unwrap();
                    let _ = client.recv_event().await;
                    let mut executed = Vec::new();
                    while let Some(ServerEvent::ComputerCommands { updates, .. }) =
                        client.recv_event().await
                    {
                        executed.extend(updates.into_iter().filter_map(|item| item.command));
                    }
                    let count = if enabled { accepted } else { commands.len() };
                    assert_eq!(executed, commands[..count], "{lines:?}, visual={enabled}");
                    client.send_event(ClientEvent::SessionStop).await.unwrap();
                    task.await.unwrap().unwrap();
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_gesture_cannot_be_verified_against_its_own_decision_frame() {
            let (mut client, mut turns, task) = start_watch_test(true, TurnProfile::Standard).await;
            let first = turns.recv().await.unwrap();
            let drag = CommandBody::Drag {
                from: Point::new(200.0, 510.0),
                to: Point::new(350.0, 510.0),
            };
            first.emit(drag.clone()).await;
            finish_one(&mut client, first, drag, 20).await;
            assert!(matches!(
                timeout(Duration::from_millis(1), client.recv_event()).await.unwrap(),
                Some(ServerEvent::Error { code, .. }) if code == "stale_observation"
            ));
            assert!(turns.try_recv().is_err());
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            task.await.unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn limited_drag_rechecks_activation_without_replaying_it() {
            for confirmed in [true, false] {
                let (mut client, mut turns, task) =
                    start_watch_test(true, TurnProfile::Standard).await;
                let to = Point::new(500.0, 500.0);
                let mut from = Point::new(300.0, 300.0);
                for (at, observed) in [
                    (40, Point::new(390.0, 310.0)),
                    (60, Point::new(450.0, 321.0)),
                ] {
                    let turn = turns.recv().await.unwrap();
                    assert_eq!(turn.observation.visual_warning, None);
                    let drag = CommandBody::Drag { from, to };
                    turn.emit(drag.clone()).await;
                    let feedback = DragFeedback {
                        from,
                        to,
                        observed,
                        display_id: 0,
                        frame_generation: 1,
                        capture_ntp_ms: at,
                        destination: (confirmed || at == 40).then_some(to),
                    };
                    finish_with_observation(
                        &mut client,
                        turn,
                        drag,
                        frame(at, 1),
                        vec![],
                        Some(feedback),
                    )
                    .await;
                    from = observed;
                }
                let mut check = turns.recv().await.unwrap();
                assert_eq!(
                    check.observation.visual_warning,
                    confirmed.then_some(skydive_copilot::VisualWarning::LimitedVertical)
                );
                check
                    .emit(CommandBody::Press {
                        key: "Space".into(),
                    })
                    .await;
                if confirmed {
                    reply_to_refresh(&mut client, 80).await;
                    check.release.closed().await;
                    let fresh = turns.recv().await.unwrap();
                    assert_eq!(fresh.observation.visual_warning, None);
                    assert!(fresh.observation.drag_feedback.is_none());
                    assert!(
                        fresh
                            .observation
                            .inspect_summary
                            .as_deref()
                            .unwrap()
                            .contains("Activation withheld")
                    );
                    fresh
                        .emit(CommandBody::Hold {
                            target: "Right".into(),
                        })
                        .await;
                    assert!(
                        matches!(client.recv_event().await, Some(ServerEvent::ComputerCommands { updates, .. })
                        if updates[0].input_video_capture_ntp_ms == 80 && matches!(updates[0].command, Some(CommandBody::Hold { .. })))
                    );
                    client.send_event(ClientEvent::SessionStop).await.unwrap();
                } else {
                    assert!(
                        matches!(client.recv_event().await, Some(ServerEvent::ComputerCommands { updates, .. })
                        if matches!(updates[0].command, Some(CommandBody::Press { .. })))
                    );
                    client.send_event(ClientEvent::SessionStop).await.unwrap();
                }
                let metrics = task.await.unwrap();
                assert_eq!(metrics.alignment_rechecks, usize::from(confirmed));
                assert_eq!(metrics.limited_drags, usize::from(confirmed));
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_rejected_second_stroke_does_not_report_or_replay_the_first() {
            let (mut client, mut turns, task) = start_watch_test(true, TurnProfile::Standard).await;
            let mut first = turns.recv().await.unwrap();
            for line in ["drag 100,100 300,100", "drag 600,400 750,420"] {
                first
                    .emit(skydive_proto::parse_dsl_line(line).unwrap().unwrap())
                    .await;
            }
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::ComputerCommands { .. })
            ));
            let Some(ServerEvent::ComputerCommands { batch_seq, updates }) =
                timeout(Duration::from_millis(10), client.recv_event())
                    .await
                    .unwrap()
            else {
                panic!("expected a separate stroke")
            };
            client
                .send_event(ClientEvent::ComputerInputNack {
                    batch_seq,
                    aborted_from_command_id: updates[0].id.clone(),
                    reason: NackReason::StaleFrame,
                })
                .await
                .unwrap();
            reply_to_refresh(&mut client, 40).await;
            first.release.closed().await;
            let turn = turns.recv().await.unwrap();
            let recovery = &turn.observation;
            assert_eq!(recovery.capture_ntp_ms, 40);
            assert_eq!(recovery.gesture, skydive_proto::VisualGesture::Idle);
            assert!(recovery.drag_feedback.is_none());
            assert!(
                recovery
                    .inspect_summary
                    .as_deref()
                    .unwrap()
                    .contains("already took effect")
            );
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            task.await.unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn placement_needs_a_fresh_check_and_can_reacquire_instead_of_finishing() {
            use skydive_proto::VisualGesture;

            let (mut client, mut turns, task) = start_watch_test(true, TurnProfile::Standard).await;
            let first = turns.recv().await.unwrap();
            let drag = CommandBody::Drag {
                from: Point::new(160.0, 400.0),
                to: Point::new(260.0, 410.0),
            };
            let activate = CommandBody::Press {
                key: "Space".into(),
            };
            first.emit(drag.clone()).await;
            first.emit(activate.clone()).await;
            finish_one(&mut client, first, drag, 40).await;

            let positioned = turns.recv().await.unwrap();
            assert_eq!(positioned.observation.gesture, VisualGesture::Dragged);
            assert!(!positioned.observation.fast_watch);
            positioned.emit(activate.clone()).await;
            finish_one(&mut client, positioned, activate, 60).await;
            let released = turns.recv().await.unwrap();
            assert_eq!(released.observation.gesture, VisualGesture::Activated);
            released
                .emit(CommandBody::Done {
                    summary: "Placed".into(),
                })
                .await;
            released.finish();
            reply_to_refresh(&mut client, 80).await;
            let verify = turns.recv().await.unwrap();
            assert_eq!(verify.observation.gesture, VisualGesture::Idle);
            assert!(
                verify
                    .observation
                    .inspect_summary
                    .as_deref()
                    .unwrap()
                    .contains("settled inside")
            );
            let correction = CommandBody::Drag {
                from: Point::new(220.0, 430.0),
                to: Point::new(255.0, 405.0),
            };
            verify.emit(correction.clone()).await;
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::ComputerCommands { updates, .. })
                    if updates[0].input_video_capture_ntp_ms == 80
                        && updates[0].command.as_ref() == Some(&correction)
            ));
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            let metrics = task.await.unwrap();
            assert_eq!(
                (metrics.manipulation_checks, metrics.deferred_gestures),
                (2, 1)
            );
            assert_eq!(metrics.fresh_retries, 1);
        }

        #[tokio::test(start_paused = true)]
        async fn motion_wait_stops_a_stalled_trailer_but_does_not_cut_a_held_key() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("wait").with_instant_router(false),
                server,
                Arc::new(GatedRunner(runner)),
            );
            let task = tokio::spawn(actor.run());
            let _ = client.recv_event().await;
            client.push_observation(frame(20, 1), vec![preview(10, false)]);
            client.send_event(voice_input(false)).await.unwrap();
            let _ = client.recv_event().await;
            let mut first = turns.recv().await.unwrap();
            let wait = StreamedTurnItem::Command(CommandBody::Sleep { ms: 300 });
            first.commands.send(wait.clone()).await.unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::ComputerCommands { .. })
            ));
            let Some(ServerEvent::TelemetryFrame {
                frame_id,
                stage_timings: Some(timing),
                ..
            }) = timeout(Duration::from_secs(2), client.recv_event())
                .await
                .unwrap()
            else {
                panic!("expected an observation boundary");
            };
            assert!(timing.observation_cutoff_ms.is_some());
            first.release.closed().await;
            client.push_observation(frame(40, 1), vec![preview(30, false)]);
            client
                .send_event(ClientEvent::ComputerCommandResults {
                    batch_seq: frame_id,
                    settled_in_ms: 300,
                    results: vec![],
                })
                .await
                .unwrap();
            let next = turns.recv().await.unwrap();
            assert_eq!(next.observation.capture_ntp_ms, 40);
            for cmd in [
                StreamedTurnItem::Command(CommandBody::Hold { target: "S".into() }),
                wait,
            ] {
                next.commands.send(cmd).await.unwrap();
                assert!(
                    matches!(client.recv_event().await, Some(ServerEvent::ComputerCommands { updates, .. }) if updates[0].op == CommandUpdateOp::Ready)
                );
            }
            assert!(
                timeout(Duration::from_millis(400), client.recv_event())
                    .await
                    .is_err()
            );
            next.commands
                .send(StreamedTurnItem::Command(CommandBody::Release))
                .await
                .unwrap();
            assert!(
                matches!(client.recv_event().await, Some(ServerEvent::ComputerCommands { updates, .. }) if updates[0].command == Some(CommandBody::Release))
            );
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            task.await.unwrap().unwrap();
        }

        #[tokio::test]
        async fn inspect_ends_a_stalled_generation_without_replaying_its_tail() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let handle = tokio::spawn(
                SessionActor::new(
                    SessionConfig::sidecar("inspect"),
                    server,
                    Arc::new(GatedRunner(runner)),
                )
                .run(),
            );
            timeout(Duration::from_secs(2), async {
                let _ = client.recv_event().await;
                client.push_screen_frame(frame(10, 1));
                client.send_event(voice_input(false)).await.unwrap();
                let _ = client.recv_event().await;
                let mut first = turns.recv().await.unwrap();
                for cmd in [
                    CommandBody::Inspect,
                    CommandBody::Sleep { ms: 3_000 },
                    CommandBody::Press {
                        key: "Enter".into(),
                    },
                ] {
                    first
                        .commands
                        .send(StreamedTurnItem::Command(cmd))
                        .await
                        .unwrap();
                }
                let Some(ServerEvent::ComputerCommands { updates, .. }) = client.recv_event().await
                else {
                    panic!("missing inspect");
                };
                assert_eq!(updates[0].command, Some(CommandBody::Inspect));
                let id = updates[0].id.clone();
                client
                    .send_event(ClientEvent::ComputerInspectResult {
                        id: id.clone(),
                        frontmost_app: "Editor".into(),
                        window_bounds: RectPx::default(),
                        focused_element: None,
                        interactive_nodes: vec![],
                    })
                    .await
                    .unwrap();
                let Some(ServerEvent::TelemetryFrame {
                    frame_id,
                    stage_timings: Some(timings),
                    ..
                }) = client.recv_event().await
                else {
                    panic!("the old response emitted a speculative action after inspect");
                };
                assert!(timings.observation_cutoff_ms.is_some());
                first.release.closed().await;
                assert!(turns.try_recv().is_err());
                // An unchanged screen is still a new observation, not a second image.
                client.push_screen_frame(frame(20, 1));
                let results = ClientEvent::ComputerCommandResults {
                    batch_seq: frame_id,
                    settled_in_ms: 60,
                    results: vec![skydive_proto::CommandExecutionResult {
                        command_id: id,
                        ok: true,
                        snapped_point: None,
                        tracked_target: None,
                        drag_feedback: None,
                        error: None,
                        timing: skydive_proto::CommandTiming::default(),
                    }],
                };
                client.send_event(results.clone()).await.unwrap();
                let next = turns.recv().await.unwrap();
                assert_eq!(next.observation.curr_screen_webp, b"image"[..]);
                assert!(next.observation.prev_keyframe_webp.is_none());
                assert!(next.observation.inspect_summary.unwrap().contains("Editor"));
                client.send_event(results).await.unwrap();
                next.commands
                    .send(StreamedTurnItem::Command(CommandBody::Press {
                        key: "Tab".into(),
                    }))
                    .await
                    .unwrap();
                let Some(ServerEvent::ComputerCommands { batch_seq, updates }) =
                    client.recv_event().await
                else {
                    panic!("late results displaced the replacement turn");
                };
                assert_eq!(batch_seq, frame_id + 1);
                assert_eq!(updates[0].input_video_capture_ntp_ms, 20);
                assert!(turns.try_recv().is_err());
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                handle.await.unwrap().unwrap();
            })
            .await
            .expect("inspect waited for the upstream generation to end");
        }

        #[tokio::test]
        async fn a_partial_cannot_invoke_the_router_or_start_a_model_turn() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let handle = tokio::spawn(
                SessionActor::new(
                    SessionConfig::sidecar("partial").with_instant_router(true),
                    server,
                    Arc::new(GatedRunner(runner)),
                )
                .run(),
            );
            let _ = client.recv_event().await;
            for text in ["click", "send the report", "type the answer"] {
                let mut event = voice_input(false);
                if let ClientEvent::InputTextAppend {
                    text: s, partial, ..
                } = &mut event
                {
                    *partial = true;
                    text.clone_into(s);
                }
                client.send_event(event).await.unwrap();
                assert!(matches!(
                    client.recv_event().await,
                    Some(ServerEvent::InputAccepted { .. })
                ));
            }
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::SessionClosed { .. })
            ));
            handle.await.unwrap().unwrap();
            assert!(turns.try_recv().is_err());
        }

        #[tokio::test]
        async fn barge_in_retires_the_independent_review_without_dispatching_the_claim() {
            #[derive(Debug)]
            struct Reviewing(GatedRunner);
            impl TurnRunner for Reviewing {
                fn supports_review(&self) -> bool {
                    true
                }

                fn stream_turn<'a>(
                    &'a self,
                    prefix: &'a ConversationPrefix,
                    tail: &'a TemporalVisionBundle,
                    commands: mpsc::Sender<StreamedTurnItem>,
                ) -> TurnFuture<'a> {
                    self.0.stream_turn(prefix, tail, commands)
                }
            }

            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("interrupt-review").with_instant_router(false),
                server,
                Arc::new(Reviewing(GatedRunner(runner))),
            );
            let task = tokio::spawn(async move {
                let mut metrics = SessionMetrics::default();
                actor.run_with_metrics(&mut metrics).await.unwrap();
                metrics
            });
            let _ = client.recv_event().await;
            client.push_observation(frame(20, 1), vec![preview(10, false)]);
            client.send_event(voice_input(false)).await.unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::InputAccepted { .. })
            ));
            let first = turns.recv().await.unwrap();
            first
                .emit(CommandBody::Done {
                    summary: "Found".into(),
                })
                .await;
            first
                .commands
                .send(StreamedTurnItem::Completed {
                    ttft_ms: 1,
                    usage: skydive_copilot::ResponseUsage::default(),
                    stage_timings: skydive_proto::StageTimings::default(),
                })
                .await
                .unwrap();
            first.finish();
            let review = timeout(Duration::from_secs(2), turns.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(review.observation.context_frames.is_empty());
            client
                .send_event(ClientEvent::VoiceBargeIn {
                    speech_start_ntp_ms: 22,
                })
                .await
                .unwrap();
            assert!(matches!(
                timeout(Duration::from_secs(2), client.recv_event()).await.unwrap(),
                Some(ServerEvent::ComputerCommands { batch_seq: 1, updates })
                    if updates.len() == 1 && updates[0].op == CommandUpdateOp::Cancelled
            ));
            timeout(Duration::from_secs(2), review.commands.closed())
                .await
                .unwrap();
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            let metrics = task.await.unwrap();
            assert_eq!(
                (metrics.requests, metrics.completed, metrics.images),
                (2, 1, 3)
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_standalone_approval_is_not_an_empty_response_to_retry() {
            let (mut client, server) = in_memory_pair(16);
            let confirm = CommandBody::Confirm {
                reason: "Continue the operation?".into(),
            };
            let runner = ScriptedTurnRunner::new(vec![
                vec![confirm.clone()],
                vec![CommandBody::Press {
                    key: "Enter".into(),
                }],
            ]);
            let actor = SessionActor::new(
                SessionConfig::sidecar("approval").with_instant_router(false),
                server,
                Arc::new(runner),
            )
            .with_interactive_approvals();
            let task = tokio::spawn(actor.run());
            client.send_event(voice_input(false)).await.unwrap();
            let check_id = loop {
                match client.recv_event().await.unwrap() {
                    ServerEvent::ComputerSafetyFinished {
                        check_id, outcome, ..
                    } => {
                        assert_eq!(outcome, SafetyOutcome::ConfirmRequired);
                        break check_id;
                    }
                    ServerEvent::SessionCreated { .. }
                    | ServerEvent::InputAccepted { .. }
                    | ServerEvent::ComputerSafetyStarted { .. } => {}
                    other => panic!("unexpected event: {other:?}"),
                }
            };
            client
                .send_event(ClientEvent::ComputerCommandResults {
                    batch_seq: 0,
                    settled_in_ms: 0,
                    results: Vec::new(),
                })
                .await
                .unwrap();
            assert!(
                timeout(Duration::from_secs(1), client.recv_event())
                    .await
                    .is_err()
            );
            client
                .send_event(ClientEvent::ComputerSafetyDecision {
                    check_id,
                    approved: true,
                    scope: ApprovalScope::Once,
                })
                .await
                .unwrap();
            assert!(matches!(client.recv_event().await,
                Some(ServerEvent::ComputerCommands { updates, .. })
                    if updates.len() == 1 && updates[0].command.as_ref() == Some(&confirm)));
            assert!(matches!(client.recv_event().await,
                Some(ServerEvent::TelemetryFrame { model_calls, .. }) if model_calls.len() == 1));
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            task.await.unwrap().unwrap();
        }

        #[tokio::test]
        async fn missing_or_conflicting_receipts_cannot_authorize_repeating_the_input() {
            use skydive_proto::{CommandExecutionResult, CommandTiming};

            for (copies, pause) in [(0, false), (2, false), (0, true)] {
                let input = CommandBody::Text {
                    content: "marker".into(),
                };
                let (mut client, server) = in_memory_pair(16);
                let runner = ScriptedTurnRunner::new(vec![
                    vec![input.clone()],
                    vec![CommandBody::Sleep { ms: 30 }],
                    vec![
                        input,
                        CommandBody::Press {
                            key: "Enter".into(),
                        },
                    ],
                ]);
                let actor = SessionActor::new(
                    SessionConfig::sidecar("uncertain").with_instant_router(false),
                    server,
                    Arc::new(runner),
                );
                let task = tokio::spawn(actor.run());
                client.send_event(voice_input(false)).await.unwrap();
                let mut results = Vec::new();
                let mut sent = Vec::new();
                loop {
                    match client.recv_event().await.unwrap() {
                        ServerEvent::ComputerCommands { batch_seq, updates } => {
                            for update in updates {
                                sent.extend(update.command);
                                for _ in 0..if batch_seq == 1 { copies } else { 1 } {
                                    results.push(CommandExecutionResult {
                                        command_id: update.id.clone(),
                                        ok: true,
                                        error: None,
                                        snapped_point: None,
                                        tracked_target: None,
                                        drag_feedback: None,
                                        timing: CommandTiming::default(),
                                    });
                                }
                            }
                        }
                        ServerEvent::TelemetryFrame { frame_id: 1, .. } if pause => {
                            client.send_event(ClientEvent::SessionPause).await.unwrap();
                            assert_eq!(
                                client.recv_event().await.unwrap().cancelled_batch(),
                                Some(1)
                            );
                            client.send_event(ClientEvent::SessionResume).await.unwrap();
                            reply_to_refresh(&mut client, 1).await;
                        }
                        ServerEvent::TelemetryFrame { frame_id, .. } => {
                            assert!(frame_id < 3, "retry should have been held");
                            client
                                .send_event(ClientEvent::ComputerCommandResults {
                                    batch_seq: frame_id,
                                    settled_in_ms: 1,
                                    results: std::mem::take(&mut results),
                                })
                                .await
                                .unwrap();
                        }
                        ServerEvent::ComputerSafetyFinished {
                            outcome,
                            explanation,
                            repeat_target,
                            ..
                        } => {
                            assert_eq!(outcome, SafetyOutcome::ConfirmRequired);
                            assert_eq!(repeat_target, Some(skydive_proto::RepeatTarget::Focused));
                            assert!(!explanation.contains("marker"));
                            break;
                        }
                        ServerEvent::SessionCreated { .. }
                        | ServerEvent::InputAccepted { .. }
                        | ServerEvent::ComputerSafetyStarted { .. } => {}
                        other => panic!("unexpected event: {other:?}"),
                    }
                }
                assert!(matches!(
                    sent.as_slice(),
                    [CommandBody::Text { .. }, CommandBody::Sleep { .. }]
                ));
                client.send_event(ClientEvent::SessionStop).await.unwrap();
                task.await.unwrap().unwrap();
            }
        }

        #[tokio::test]
        async fn barge_in_retires_a_blocked_stream_and_its_pending_approval() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("sess-voice"),
                server,
                Arc::new(GatedRunner(runner)),
            );
            let handle = tokio::spawn(actor.run());

            let _ = client.recv_event().await; // SessionCreated
            client.send_event(voice_input(false)).await.unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::InputAccepted { .. })
            ));
            let mut first = turns.recv().await.unwrap();
            first
                .commands
                .send(StreamedTurnItem::Command(CommandBody::Move {
                    point: Point::new(200.0, 200.0),
                }))
                .await
                .unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::ComputerCommands { batch_seq: 1, .. })
            ));
            first
                .commands
                .send(StreamedTurnItem::Command(CommandBody::Confirm {
                    reason: "Submit the form?".to_owned(),
                }))
                .await
                .unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::ComputerSafetyStarted { .. })
            ));
            let Some(ServerEvent::ComputerSafetyFinished { check_id, .. }) =
                client.recv_event().await
            else {
                panic!("expected a pending confirmation");
            };

            client
                .send_event(ClientEvent::VoiceBargeIn {
                    speech_start_ntp_ms: 4_200,
                })
                .await
                .unwrap();
            assert!(matches!(
                timeout(Duration::from_secs(2), client.recv_event()).await.unwrap(),
                Some(ServerEvent::ComputerCommands { batch_seq: 1, ref updates })
                    if updates[0].op == CommandUpdateOp::Cancelled
                        && updates[0].input_video_capture_ntp_ms == 4_200
            ));
            timeout(Duration::from_secs(2), first.release.closed())
                .await
                .unwrap();
            assert!(first.commands.is_closed());

            client.send_event(voice_input(true)).await.unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::InputAccepted { .. })
            ));
            let mut second = turns.recv().await.unwrap();
            client
                .send_event(ClientEvent::ComputerSafetyDecision {
                    check_id,
                    approved: true,
                    scope: ApprovalScope::Session,
                })
                .await
                .unwrap();
            client
                .send_event(ClientEvent::ComputerInputNack {
                    batch_seq: 1,
                    aborted_from_command_id: "cmd-1".into(),
                    reason: NackReason::WindowChanged,
                })
                .await
                .unwrap();
            client
                .send_event(ClientEvent::ComputerCommandResults {
                    batch_seq: 1,
                    settled_in_ms: 10,
                    results: vec![],
                })
                .await
                .unwrap();
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            assert!(matches!(
                timeout(Duration::from_secs(2), client.recv_event())
                    .await
                    .unwrap(),
                Some(ServerEvent::SessionClosed { .. })
            ));
            timeout(Duration::from_secs(2), second.release.closed())
                .await
                .unwrap();
            handle.await.unwrap().unwrap();
        }

        #[tokio::test]
        async fn steer_preempts_before_first_delta_and_resume_requires_a_fresh_observation() {
            let (runner, mut turns) = mpsc::unbounded_channel();
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("steer"),
                server,
                Arc::new(GatedRunner(runner)),
            );
            let handle = tokio::spawn(actor.run());
            timeout(Duration::from_secs(2), async {
                let _ = client.recv_event().await;
                client.send_event(voice_input(false)).await.unwrap();
                let _ = client.recv_event().await;
                let mut first = turns.recv().await.unwrap();
                client.send_event(voice_input(true)).await.unwrap();
                assert!(matches!(
                    client.recv_event().await,
                    Some(ServerEvent::InputAccepted { .. })
                ));
                assert!(matches!(
                    client.recv_event().await,
                    Some(ServerEvent::ComputerCommands { batch_seq: 1, updates })
                        if updates[0].op == CommandUpdateOp::Cancelled
                ));
                first.release.closed().await;
                let mut next = turns.recv().await.unwrap();
                client.send_event(ClientEvent::SessionPause).await.unwrap();
                assert!(matches!(
                    client.recv_event().await,
                    Some(ServerEvent::ComputerCommands { batch_seq: 2, updates })
                        if updates[0].op == CommandUpdateOp::Cancelled
                ));
                next.release.closed().await;
                client.send_event(ClientEvent::SessionResume).await.unwrap();
                let Some(ServerEvent::ComputerInspectStarted { id, .. }) =
                    client.recv_event().await
                else {
                    panic!("resume must not replay a cancelled batch");
                };
                client
                    .send_event(ClientEvent::ComputerInspectResult {
                        id,
                        frontmost_app: "Editor".into(),
                        window_bounds: RectPx::default(),
                        focused_element: None,
                        interactive_nodes: vec![],
                    })
                    .await
                    .unwrap();
                let mut resumed = turns.recv().await.unwrap();
                resumed
                    .commands
                    .send(StreamedTurnItem::Command(CommandBody::Move {
                        point: Point::new(300.0, 100.0),
                    }))
                    .await
                    .unwrap();
                assert!(matches!(
                    client.recv_event().await,
                    Some(ServerEvent::ComputerCommands { batch_seq: 3, updates })
                        if updates[0].op == CommandUpdateOp::Ready
                ));
                let producer = client.control_sender();
                drop(client);
                resumed.release.closed().await;
                handle.await.unwrap().unwrap();
                assert!(producer.is_closed());
            })
            .await
            .expect("control events must not wait for model completion");
        }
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("linux".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                    tracked_target: None,
                    drag_feedback: None,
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("linux".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                target_os: Some("windows".to_owned()),
                desktop_state: None,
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
                visual_control: false,
                desktop_state: None,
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
                        tracked_target: None,
                        drag_feedback: None,
                        error: None,
                        timing: CommandTiming::default(),
                    },
                    CommandExecutionResult {
                        command_id: cmd_ids[1].clone(),
                        ok: false,
                        snapped_point: None,
                        tracked_target: None,
                        drag_feedback: None,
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
                visual_control: false,
                desktop_state: None,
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
                visual_control: false,
                desktop_state: None,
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
