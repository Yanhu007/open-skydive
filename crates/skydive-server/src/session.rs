//! Core `SessionActor` orchestrating capture observations, line-streamed DSL dispatch,
//! mid-flight steering preemption, `nack` -> `inspect` escalation, and `Guardian` approvals.

use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use skydive_copilot::{
    ConversationPrefix, DEFAULT_COPILOT_MODEL, StreamedTurnItem, TemporalVisionBundle,
};
use skydive_guardian::{ActionContext, GuardianEngine};
use skydive_proto::{
    AxDiffTracker, ClientEvent, CommandBody, CommandUpdate, CommandUpdateOp, InspectScope,
    SafetyOutcome, SafetyTier, ServerEvent, ServerMode, SessionCapabilities, format_ax_diff,
};
use skydive_transport::{ServerTransport, TransportError};
use tokio::sync::mpsc;

use crate::instant_router::InstantRouter;
use crate::turn_runner::TurnRunner;

/// Configuration for a [`SessionActor`].
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Unique session identifier.
    pub session_id: String,
    /// Sidecar vs. remote deployment mode.
    pub server_mode: ServerMode,
    /// Upstream model identifier (`gpt-6.1-terra`).
    pub model: String,
    /// Advertised session capabilities.
    pub capabilities: SessionCapabilities,
    /// Enables the zero-model `< 25 ms` [`InstantRouter`] fast path before invoking `TurnRunner`.
    pub enable_instant_router: bool,
}

impl SessionConfig {
    /// Creates a default local Sidecar configuration for `gpt-6.1-terra`.
    pub fn sidecar(session_id: impl Into<String>) -> Self {
        let enable_instant_router = std::env::var("SKYDIVE_INSTANT_ROUTER")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        Self {
            session_id: session_id.into(),
            server_mode: ServerMode::Sidecar,
            model: std::env::var("SKYDIVE_MODEL")
                .ok()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_COPILOT_MODEL.to_owned()),
            capabilities: SessionCapabilities {
                supports_shm_frames: true,
                ..SessionCapabilities::default()
            },
            enable_instant_router,
        }
    }

    /// Enables or disables the pre-LLM [`InstantRouter`] fast path on this session.
    #[must_use]
    pub const fn with_instant_router(mut self, enabled: bool) -> Self {
        self.enable_instant_router = enabled;
        self
    }
}

/// Stateful per-session orchestrator actor.
#[derive(Debug)]
pub struct SessionActor {
    config: SessionConfig,
    transport: ServerTransport,
    runner: Arc<dyn TurnRunner>,
    guardian: GuardianEngine,
    instant_router: InstantRouter,
    prefix: Option<ConversationPrefix>,
    prev_keyframe_webp: Option<Bytes>,
    latest_action_ctx: ActionContext,
    ax_diff_tracker: AxDiffTracker,
    pending_inspect_summary: Option<String>,
    batch_seq: u64,
    command_seq: u64,
    frame_seq: u64,
    submission_seq: u64,
    paused: bool,
    goal_completed: bool,
    awaiting_nack_inspect: bool,
    consecutive_inspect_turns: u8,
}

impl SessionActor {
    /// Creates a new `SessionActor` wired to `transport` and `runner`.
    pub fn new(
        config: SessionConfig,
        transport: ServerTransport,
        runner: Arc<dyn TurnRunner>,
    ) -> Self {
        Self {
            config,
            transport,
            runner,
            guardian: GuardianEngine::new(),
            instant_router: InstantRouter::for_current_os(),
            prefix: None,
            prev_keyframe_webp: None,
            latest_action_ctx: ActionContext::default(),
            ax_diff_tracker: AxDiffTracker::new(),
            pending_inspect_summary: None,
            batch_seq: 0,
            command_seq: 0,
            frame_seq: 0,
            submission_seq: 0,
            paused: false,
            goal_completed: false,
            awaiting_nack_inspect: false,
            consecutive_inspect_turns: 0,
        }
    }

    /// Runs the session event loop until the client sends `session.stop` or disconnects.
    #[allow(clippy::too_many_lines)]
    pub async fn run(mut self) -> Result<(), TransportError> {
        self.transport
            .send_event(ServerEvent::SessionCreated {
                session_id: self.config.session_id.clone(),
                server_mode: self.config.server_mode,
                model: self.config.model.clone(),
                capabilities: self.config.capabilities.clone(),
            })
            .await?;

        while let Some(event) = self.transport.recv_event().await {
            match event {
                ClientEvent::InputTextAppend {
                    client_event_id,
                    submission_id,
                    text,
                    mode,
                    steer,
                    partial,
                } => {
                    self.submission_seq += 1;
                    let sub_id = if submission_id.is_empty() {
                        format!("sub-{}", self.submission_seq)
                    } else {
                        submission_id
                    };
                    self.transport
                        .send_event(ServerEvent::InputAccepted {
                            client_event_id,
                            submission_id: sub_id,
                        })
                        .await?;

                    if (steer || partial)
                        && let Some(prefix) = &mut self.prefix
                    {
                        prefix.append_steer(&text);
                        if steer && self.batch_seq > 0 {
                            self.transport
                                .send_event(ServerEvent::ComputerCommands {
                                    batch_seq: self.batch_seq,
                                    updates: vec![CommandUpdate {
                                        op: CommandUpdateOp::Cancelled,
                                        id: format!("cmd-{}", self.command_seq),
                                        input_video_capture_ntp_ms: 0,
                                        frame_generation: 0,
                                        command: None,
                                    }],
                                })
                                .await?;
                        }
                    } else {
                        self.goal_completed = false;
                        self.prefix = Some(ConversationPrefix::new(
                            self.config.model.clone(),
                            &text,
                            mode,
                        ));
                    }

                    if !self.paused {
                        if self.config.enable_instant_router
                            && !steer
                            && mode == skydive_proto::ExecutionMode::Act
                            && let Some(instant_cmds) = self.instant_router.try_route(
                                &text,
                                self.latest_action_ctx.target_app.as_deref(),
                                Instant::now(),
                            )
                        {
                            self.execute_instant_batch(instant_cmds).await?;
                        } else {
                            self.execute_streaming_turn().await?;
                        }
                    }
                }
                ClientEvent::VoiceBargeIn {
                    speech_start_ntp_ms,
                } => {
                    // Full-duplex human voice barge-in: immediately cancel any pending batch.
                    self.goal_completed = false;
                    if self.batch_seq > 0 {
                        self.transport
                            .send_event(ServerEvent::ComputerCommands {
                                batch_seq: self.batch_seq,
                                updates: vec![CommandUpdate {
                                    op: CommandUpdateOp::Cancelled,
                                    id: format!("cmd-{}", self.command_seq),
                                    input_video_capture_ntp_ms: speech_start_ntp_ms,
                                    frame_generation: 0,
                                    command: None,
                                }],
                            })
                            .await?;
                    }
                }
                ClientEvent::ComputerCommandResults {
                    settled_in_ms,
                    results,
                    ..
                } => {
                    if let Some(prefix) = &mut self.prefix {
                        let ok_count = results.iter().filter(|r| r.ok).count();
                        let errors: Vec<String> = results
                            .iter()
                            .filter_map(|r| {
                                r.error.as_ref().map(|e| format!("{}:{e}", r.command_id))
                            })
                            .collect();
                        let summary = if errors.is_empty() {
                            format!("{ok_count}/{} ok", results.len())
                        } else {
                            format!(
                                "{ok_count}/{} ok, errors=[{}]",
                                results.len(),
                                errors.join("; ")
                            )
                        };
                        let app = self
                            .latest_action_ctx
                            .target_app
                            .as_deref()
                            .unwrap_or("unknown");
                        prefix.append_completed_step(app, &summary, settled_in_ms);
                        if errors.is_empty() {
                            prefix.reset_effort();
                        } else {
                            self.goal_completed = false;
                            prefix.escalate_effort();
                        }
                    }
                    if !self.paused && !self.goal_completed {
                        self.execute_streaming_turn().await?;
                    }
                }
                ClientEvent::ComputerInputNack {
                    aborted_from_command_id,
                    reason,
                    ..
                } => {
                    // A nack aborts the remainder of the streamed batch (including any trailing `done`),
                    // so the goal is not completed and must continue on the recovery turn.
                    self.goal_completed = false;
                    if let Some(prefix) = &mut self.prefix {
                        prefix.append_nack(&format!("{reason:?}"), &aborted_from_command_id);
                    }
                    self.awaiting_nack_inspect = true;
                    self.transport
                        .send_event(ServerEvent::ComputerInspectStarted {
                            id: format!("insp-{}", self.batch_seq),
                            scope: InspectScope::FrontmostWindow,
                        })
                        .await?;
                }
                ClientEvent::ComputerInspectResult {
                    frontmost_app,
                    window_bounds,
                    focused_element,
                    interactive_nodes,
                    ..
                } => {
                    self.latest_action_ctx.target_app = Some(frontmost_app.clone());
                    self.latest_action_ctx.focused_element = focused_element;
                    let diff = self.ax_diff_tracker.update(
                        &frontmost_app,
                        window_bounds,
                        &interactive_nodes,
                    );
                    self.pending_inspect_summary =
                        Some(format_ax_diff(&diff, self.consecutive_inspect_turns));
                    if self.awaiting_nack_inspect {
                        self.awaiting_nack_inspect = false;
                        if !self.paused && !self.goal_completed {
                            self.execute_streaming_turn().await?;
                        }
                    }
                }
                ClientEvent::ComputerSafetyDecision {
                    check_id,
                    approved,
                    scope,
                } => {
                    if let Some(pending) = self.guardian.resolve(&check_id, approved, scope)
                        && approved
                    {
                        self.emit_ready_command(pending.command, 0, 0).await?;
                    }
                }
                ClientEvent::MemoryHistoryPage { entries, .. } => {
                    if !entries.is_empty() {
                        let summary_lines: Vec<String> = entries
                            .iter()
                            .take(16)
                            .map(|e| {
                                format!("Step {} ({}): {}", e.step_index, e.app_name, e.summary)
                            })
                            .collect();
                        self.pending_inspect_summary = Some(format!(
                            "[Recalled {} historical steps]\n{}",
                            entries.len(),
                            summary_lines.join("\n")
                        ));
                    }
                }
                ClientEvent::MemoryAttachmentChunk { .. } | ClientEvent::AnnotationsClear => {}
                ClientEvent::SessionPause => {
                    self.paused = true;
                }
                ClientEvent::SessionResume => {
                    self.paused = false;
                }
                ClientEvent::SessionStop => {
                    self.guardian.revoke_all();
                    self.transport
                        .send_event(ServerEvent::SessionClosed {
                            code: "stopped".to_owned(),
                            reason: "client_stop".to_owned(),
                            message: "Session stopped by client.".to_owned(),
                        })
                        .await?;
                    break;
                }
            }
        }

        Ok(())
    }

    async fn execute_instant_batch(
        &mut self,
        commands: Vec<CommandBody>,
    ) -> Result<(), TransportError> {
        let frame = self.transport.try_take_screen_frame();
        let capture_ntp_ms = frame.as_ref().map_or(0, |f| f.capture_ntp_ms);
        let frame_generation = frame.as_ref().map_or(0, |f| f.frame_generation);
        self.batch_seq += 1;
        self.frame_seq += 1;

        for cmd in commands {
            let (decision, maybe_check_id) = self
                .guardian
                .evaluate_and_register(&cmd, &self.latest_action_ctx);
            match decision.outcome {
                SafetyOutcome::Allowed => {
                    self.emit_ready_command(cmd, capture_ntp_ms, frame_generation)
                        .await?;
                }
                SafetyOutcome::Blocked => {
                    self.transport
                        .send_event(ServerEvent::ComputerSafetyFinished {
                            check_id: format!("blk-{}", self.command_seq),
                            tier: SafetyTier::Tier1,
                            outcome: SafetyOutcome::Blocked,
                            explanation: decision.explanation,
                        })
                        .await?;
                    break;
                }
                SafetyOutcome::ConfirmRequired => {
                    let check_id =
                        maybe_check_id.unwrap_or_else(|| format!("chk-{}", self.batch_seq));
                    self.transport
                        .send_event(ServerEvent::ComputerSafetyStarted {
                            check_id: check_id.clone(),
                            tier: SafetyTier::Tier1,
                            target_point: self.latest_action_ctx.target_point,
                        })
                        .await?;
                    self.transport
                        .send_event(ServerEvent::ComputerSafetyFinished {
                            check_id,
                            tier: SafetyTier::Tier1,
                            outcome: SafetyOutcome::ConfirmRequired,
                            explanation: decision.explanation,
                        })
                        .await?;
                    break;
                }
                SafetyOutcome::Cancelled => break,
            }
        }

        self.transport
            .send_event(ServerEvent::TelemetryFrame {
                frame_id: self.frame_seq,
                capture_to_first_action_ms: 0,
                ttft_ms: 0,
                cached_input_tokens: 0,
                input_tokens: 0,
                output_tokens: 0,
                stage_timings: Some(skydive_proto::StageTimings {
                    capture_ntp_ms,
                    ..skydive_proto::StageTimings::default()
                }),
            })
            .await
    }

    #[allow(clippy::too_many_lines)]
    async fn execute_streaming_turn(&mut self) -> Result<(), TransportError> {
        let Some(prefix) = self.prefix.clone() else {
            return Ok(());
        };

        let frame = self.transport.try_take_screen_frame();
        let capture_ntp_ms = frame.as_ref().map_or(0, |f| f.capture_ntp_ms);
        let frame_generation = frame.as_ref().map_or(0, |f| f.frame_generation);
        let curr_webp = frame
            .as_ref()
            .map_or_else(Bytes::new, |f| f.webp_bytes.clone());
        let crop_webp = self.transport.try_take_cursor_crop().map(|c| c.webp_bytes);

        let include_prev = prefix.reasoning_effort() != skydive_proto::ReasoningEffort::Minimal;
        let tail = TemporalVisionBundle {
            prev_keyframe_webp: if include_prev {
                self.prev_keyframe_webp.clone()
            } else {
                None
            },
            curr_screen_webp: curr_webp.clone(),
            cursor_crop_2x_webp: crop_webp,
            inspect_summary: self.pending_inspect_summary.take(),
        };
        if !curr_webp.is_empty() {
            self.prev_keyframe_webp = Some(curr_webp);
        }

        self.batch_seq += 1;
        self.frame_seq += 1;
        let started = Instant::now();
        let turn_start_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let queue_ms = if capture_ntp_ms > 0 {
            u32::try_from(turn_start_unix_ms.saturating_sub(capture_ntp_ms)).unwrap_or(u32::MAX)
        } else {
            0
        };
        let mut first_action_ms: Option<u64> = None;

        let (tx, mut rx) = mpsc::channel(32);
        let runner = Arc::clone(&self.runner);
        let turn_handle = tokio::spawn(async move { runner.stream_turn(&prefix, &tail, tx).await });
        let mut saw_inspect = false;
        let mut saw_non_inspect = false;
        let mut saw_mutating_action = false;
        let mut saw_local_verify = false;

        while let Some(item) = rx.recv().await {
            match item {
                StreamedTurnItem::Command(cmd) => {
                    if first_action_ms.is_none() {
                        first_action_ms =
                            Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    }
                    // Hard guard: never accept a speculative `done` in the same turn as mutating
                    // desktop actions unless preceded by an explicit local `verify_uia` assertion.
                    if matches!(cmd, CommandBody::Done { .. })
                        && saw_mutating_action
                        && !saw_local_verify
                    {
                        continue;
                    }
                    if matches!(cmd, CommandBody::VerifyUia { .. }) {
                        saw_local_verify = true;
                    }
                    if matches!(
                        cmd,
                        CommandBody::Click { .. }
                            | CommandBody::ClickElement { .. }
                            | CommandBody::Drag { .. }
                            | CommandBody::Text { .. }
                            | CommandBody::TextElement { .. }
                            | CommandBody::FocusElement { .. }
                            | CommandBody::Press { .. }
                            | CommandBody::Hotkey { .. }
                            | CommandBody::OpenApp { .. }
                            | CommandBody::FocusApp { .. }
                            | CommandBody::OpenUri { .. }
                    ) {
                        saw_mutating_action = true;
                        saw_local_verify = false;
                    }
                    if matches!(cmd, CommandBody::Inspect) {
                        // Throttle redundant `inspect` emissions within the same streamed turn.
                        if saw_inspect {
                            continue;
                        }
                        saw_inspect = true;
                        // Hard guard: suppress consecutive inspect-only loops after 2 turns.
                        if self.consecutive_inspect_turns >= 2 {
                            self.pending_inspect_summary = Some(
                                "Guard: consecutive inspect limit reached. Rely on the current desktop screenshot and previously returned UIA nodes; perform the next action or emit `done` now."
                                    .to_owned(),
                            );
                            continue;
                        }
                    } else {
                        saw_non_inspect = true;
                    }
                    let (decision, maybe_check_id) = self
                        .guardian
                        .evaluate_and_register(&cmd, &self.latest_action_ctx);
                    match decision.outcome {
                        SafetyOutcome::Allowed => {
                            self.emit_ready_command(cmd, capture_ntp_ms, frame_generation)
                                .await?;
                        }
                        SafetyOutcome::Blocked => {
                            self.transport
                                .send_event(ServerEvent::ComputerSafetyFinished {
                                    check_id: format!("blk-{}", self.command_seq),
                                    tier: SafetyTier::Tier1,
                                    outcome: SafetyOutcome::Blocked,
                                    explanation: decision.explanation,
                                })
                                .await?;
                        }
                        SafetyOutcome::ConfirmRequired => {
                            let check_id =
                                maybe_check_id.unwrap_or_else(|| format!("chk-{}", self.batch_seq));
                            self.transport
                                .send_event(ServerEvent::ComputerSafetyStarted {
                                    check_id: check_id.clone(),
                                    tier: SafetyTier::Tier1,
                                    target_point: self.latest_action_ctx.target_point,
                                })
                                .await?;
                            self.transport
                                .send_event(ServerEvent::ComputerSafetyFinished {
                                    check_id,
                                    tier: SafetyTier::Tier1,
                                    outcome: SafetyOutcome::ConfirmRequired,
                                    explanation: decision.explanation,
                                })
                                .await?;
                        }
                        SafetyOutcome::Cancelled => {}
                    }
                }
                StreamedTurnItem::ParseError(err) => {
                    tracing::warn!(error = %err, "skipping malformed DSL line from upstream stream");
                }
                StreamedTurnItem::Completed {
                    ttft_ms,
                    usage,
                    mut stage_timings,
                } => {
                    let first_ms = first_action_ms.unwrap_or(ttft_ms);
                    stage_timings.capture_ntp_ms = capture_ntp_ms;
                    stage_timings.queue_ms = queue_ms;
                    stage_timings.capture_to_ready_ms =
                        queue_ms.saturating_add(u32::try_from(first_ms).unwrap_or(u32::MAX));
                    self.transport
                        .send_event(ServerEvent::TelemetryFrame {
                            frame_id: self.frame_seq,
                            capture_to_first_action_ms: first_ms,
                            ttft_ms,
                            cached_input_tokens: usage.cached_input_tokens,
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            stage_timings: Some(stage_timings),
                        })
                        .await?;
                }
            }
        }

        if saw_inspect && !saw_non_inspect {
            self.consecutive_inspect_turns = self.consecutive_inspect_turns.saturating_add(1);
        } else if saw_non_inspect {
            self.consecutive_inspect_turns = 0;
        } else {
            // Model emitted zero valid DSL commands; escalate reasoning effort and nudge on retry.
            if let Some(prefix) = &mut self.prefix {
                prefix.escalate_effort();
            }
            self.pending_inspect_summary = Some(
                "No valid DSL command was emitted in the previous turn. Emit the next atomic DSL command or `done \"<summary>\"` now."
                    .to_owned(),
            );
        }

        if let Ok(Err(err)) = turn_handle.await {
            self.transport
                .send_event(ServerEvent::Error {
                    code: "upstream_error".to_owned(),
                    reason: "copilot_stream_failed".to_owned(),
                    message: err.to_string(),
                })
                .await?;
        }

        Ok(())
    }

    async fn emit_ready_command(
        &mut self,
        cmd: CommandBody,
        capture_ntp_ms: u64,
        frame_generation: u64,
    ) -> Result<(), TransportError> {
        self.command_seq += 1;
        let cmd_id = format!("cmd-{}", self.command_seq);
        if matches!(cmd, CommandBody::Done { .. }) {
            self.goal_completed = true;
        }
        if let CommandBody::Label {
            ref title,
            at: None,
        } = cmd
        {
            self.transport
                .send_event(ServerEvent::ComputerLabelUpdated {
                    label_id: cmd_id.clone(),
                    title: title.clone(),
                })
                .await?;
        }
        self.transport
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: self.batch_seq,
                updates: vec![CommandUpdate {
                    op: CommandUpdateOp::Ready,
                    id: cmd_id,
                    input_video_capture_ntp_ms: capture_ntp_ms,
                    frame_generation,
                    command: Some(cmd),
                }],
            })
            .await
    }
}
