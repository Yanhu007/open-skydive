//! Core `SessionActor` orchestrating capture observations, line-streamed DSL dispatch,
//! mid-flight steering preemption, `nack` -> `inspect` escalation, and `Guardian` approvals.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use skydive_copilot::progress::ActionEvidence;
use skydive_copilot::{
    ConversationPrefix, DEFAULT_COPILOT_MODEL, StreamedTurnItem, TemporalVisionBundle,
};
use skydive_guardian::{ActionContext, GuardianEngine};
use skydive_proto::dsl::primary_modifier;
use skydive_proto::{
    AxDiffTracker, ClientEvent, CommandBody, CommandUpdate, CommandUpdateOp, InspectScope,
    ModelCall, MouseButton, OutcomeSignal, Point, ReasoningEffort, SafetyOutcome, SafetyTier,
    ServerEvent, ServerMode, SessionCapabilities, format_ax_diff, format_dsl_line,
};
use skydive_transport::{ServerTransport, TransportError};
use tokio::sync::mpsc;

use crate::instant_router::InstantRouter;
use crate::turn_runner::TurnRunner;
use crate::verification::{self, Check, EditReference, Finding};

/// Hard per-turn cap on mutating desktop actions to prevent blind speculative over-batching.
const MAX_MUTATING_ACTIONS_PER_TURN: usize = 6;
/// Maximum wheel notches per single `scroll` command (prevents coordinate-scale runaway scrolls).
const MAX_SCROLL_NOTCHES: i32 = 20;

fn is_window_launch_hotkey(keys: &[String]) -> bool {
    let lower: Vec<String> = keys.iter().map(|k| k.to_ascii_lowercase()).collect();
    let has = |k: &str| lower.iter().any(|x| x == k);
    // Terminal / app switcher shortcuts always change active window focus.
    (has("ctrl") && has("alt") && has("t"))
        || ((has("alt") || has("cmd") || has("command") || has("super") || has("win"))
            && has("tab"))
}

fn is_run_dialog_hotkey(keys: &[String]) -> bool {
    let lower: Vec<String> = keys.iter().map(|k| k.to_ascii_lowercase()).collect();
    let has = |k: &str| lower.iter().any(|x| x == k);
    ((has("win") || has("super") || has("meta") || has("cmd") || has("command")) && has("r"))
        || ((has("cmd") || has("command")) && has("space"))
}

fn is_address_bar_hotkey(keys: &[String]) -> bool {
    let lower: Vec<String> = keys.iter().map(|k| k.to_ascii_lowercase()).collect();
    let has = |k: &str| lower.iter().any(|x| x == k);
    (has("ctrl") || has("cmd") || has("command")) && has("l")
}

#[derive(Debug, Default)]
struct SelectionGuard {
    from_ms: Option<u64>,
    context_menu: bool,
}

impl SelectionGuard {
    // The menu may have opened on a previous observation. Its screenshot
    // precedes the choice, so it cannot establish what that choice selected.
    fn dispatched(&mut self, cmd: &CommandBody, capture_ms: u64) {
        if matches!(cmd, CommandBody::Scroll { .. }) {
            return;
        }
        let in_menu = std::mem::take(&mut self.context_menu);
        let selected = match cmd {
            CommandBody::Drag { .. } => true,
            CommandBody::Click { button, .. } | CommandBody::ClickElement { button, .. } => {
                self.context_menu = *button == MouseButton::Right;
                *button == MouseButton::Double || (in_menu && *button == MouseButton::Left)
            }
            CommandBody::FocusElement { .. } => in_menu,
            _ => {
                let Some(chord) = cmd.key_chord() else {
                    return;
                };
                let (mods, key) = chord.rsplit_once('+').unwrap_or(("", &chord));
                let navigation = matches!(
                    key,
                    "up" | "down"
                        | "left"
                        | "right"
                        | "arrowup"
                        | "arrowdown"
                        | "arrowleft"
                        | "arrowright"
                        | "home"
                        | "end"
                        | "pageup"
                        | "pagedown"
                        | "page_up"
                        | "page_down"
                );
                self.context_menu = matches!(
                    chord.as_str(),
                    "shift+f10" | "apps" | "menu" | "contextmenu"
                ) || (in_menu && navigation);
                (primary_modifier(mods) && key == "a")
                    || (navigation && mods.split('+').any(|m| m == "shift"))
                    || (in_menu
                        && mods.is_empty()
                        && (matches!(key, "enter" | "return" | "space") || key.len() == 1))
            }
        };
        if selected {
            self.from_ms = Some(capture_ms.max(self.from_ms.unwrap_or_default()));
        }
    }
}

fn is_save_shortcut(line: &str) -> bool {
    let Some(("hotkey" | "press", keys)) = line.split_once(' ') else {
        return false;
    };
    keys.split_once('+').is_some_and(|(modifier, key)| {
        key.eq_ignore_ascii_case("s") && primary_modifier(&modifier.to_ascii_lowercase())
    })
}

/// Counts embedded `\t` / `\n` cell/line transitions inside a `text` payload toward the per-turn
/// mutation budget and truncates at a separator boundary when the payload exceeds `remaining`.
fn cap_text_separators(content: &mut String, remaining: usize) -> (usize, bool) {
    let max_seps = remaining.saturating_sub(1);
    let mut seen_seps = 0usize;
    for (idx, ch) in content.char_indices() {
        if ch == '\t' || ch == '\n' {
            if seen_seps == max_seps {
                let cut = if ch == '\n' && idx > 0 && content.as_bytes()[idx - 1] == b'\r' {
                    idx - 1
                } else {
                    idx
                };
                content.truncate(cut);
                return (remaining, true);
            }
            seen_seps += 1;
        }
    }
    (1 + seen_seps, false)
}

/// Returns true if two clicks in the same turn target the same button within 8 normalized units.
fn is_near_duplicate_click(
    prev: (MouseButton, Option<Point>),
    curr_btn: MouseButton,
    curr_pt: Option<Point>,
) -> bool {
    if prev.0 != curr_btn {
        return false;
    }
    match (prev.1, curr_pt) {
        (None | Some(_), None) => true,
        (Some(a), Some(b)) => (a.x - b.x).abs() <= 8.0 && (a.y - b.y).abs() <= 8.0,
        _ => false,
    }
}

/// Normalizes a hotkey sequence to lowercase for same-turn duplicate detection.
fn normalize_hotkey(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| k.to_ascii_lowercase()).collect()
}

/// Returns true for hotkeys where consecutive repetition in one turn is legitimate (e.g. undo/redo/zoom/paste/nav).
fn is_repeatable_hotkey(norm_keys: &[String]) -> bool {
    norm_keys.iter().any(|k| {
        matches!(
            k.as_str(),
            "z" | "y"
                | "v"
                | "tab"
                | "backspace"
                | "delete"
                | "+"
                | "-"
                | "="
                | "plus"
                | "minus"
                | "equal"
                | "up"
                | "down"
                | "left"
                | "right"
                | "pageup"
                | "pagedown"
        )
    })
}

/// Formats a dispatched command as a compact single-line DSL record for append-only step history.
fn compact_dsl_for_history(cmd: &CommandBody) -> Option<String> {
    const MAX_LEN: usize = 160;
    if matches!(
        cmd,
        CommandBody::Sleep { .. }
            | CommandBody::Label { .. }
            | CommandBody::Box { .. }
            | CommandBody::Ink { .. }
    ) {
        return None;
    }
    let formatted = format_dsl_line(cmd);
    if formatted.chars().count() <= MAX_LEN {
        Some(formatted)
    } else {
        let truncated: String = formatted.chars().take(MAX_LEN).collect();
        Some(format!("{truncated}..."))
    }
}

/// Operator-controlled policy. Neither model output nor client events can change it.
#[derive(Debug, Clone, Copy)]
pub struct TurnPolicy {
    pub actor_effort: ReasoningEffort,
    pub review_effort: ReasoningEffort,
    pub check_window: Option<NonZeroU32>,
}

impl Default for TurnPolicy {
    fn default() -> Self {
        Self {
            actor_effort: ReasoningEffort::Low,
            review_effort: ReasoningEffort::Low,
            check_window: None,
        }
    }
}

/// Configuration for a [`SessionActor`].
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Unique session identifier.
    pub session_id: String,
    /// Sidecar vs. remote deployment mode.
    pub server_mode: ServerMode,
    /// Upstream model identifier (`gpt-6.1-terra`).
    pub model: String,
    pub policy: TurnPolicy,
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
            policy: TurnPolicy::default(),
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
    prev_keyframe: Option<(u64, Bytes)>,
    origin_reference: EditReference,
    idle_rejection: Option<Finding>,
    selection: SelectionGuard,
    latest_action_ctx: ActionContext,
    ax_diff_tracker: AxDiffTracker,
    pending_inspect_summary: Option<String>,
    last_turn_dsl: Vec<(String, String, ActionEvidence)>,
    unresolved_batch: Option<u64>,
    last_turn_truncated_count: usize,
    total_mutating_actions_emitted: usize,
    last_turn_nav_only_count: u8,
    fail_challenge_count: u8,
    nav_done_challenge_count: u8,
    zero_action_done_challenge_count: u8,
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
            prev_keyframe: None,
            origin_reference: EditReference::default(),
            idle_rejection: None,
            selection: SelectionGuard::default(),
            latest_action_ctx: ActionContext::default(),
            ax_diff_tracker: AxDiffTracker::new(),
            pending_inspect_summary: None,
            last_turn_dsl: Vec::new(),
            unresolved_batch: None,
            last_turn_truncated_count: 0,
            total_mutating_actions_emitted: 0,
            last_turn_nav_only_count: 0,
            fail_challenge_count: 0,
            nav_done_challenge_count: 0,
            zero_action_done_challenge_count: 0,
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
                    target_os,
                    max_steps,
                } => {
                    self.submission_seq += 1;
                    self.selection.context_menu = false;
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
                        self.origin_reference = EditReference::default();
                        self.prev_keyframe = None;
                        self.idle_rejection = None;
                        self.pending_inspect_summary = None;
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
                        self.total_mutating_actions_emitted = 0;
                        self.unresolved_batch = None;
                        self.prev_keyframe = None;
                        self.origin_reference = EditReference::default();
                        self.idle_rejection = None;
                        self.pending_inspect_summary = None;
                        self.last_turn_dsl.clear();
                        self.last_turn_nav_only_count = 0;
                        self.fail_challenge_count = 0;
                        self.nav_done_challenge_count = 0;
                        self.zero_action_done_challenge_count = 0;
                        let mut prefix = ConversationPrefix::new_for_os(
                            self.config.model.clone(),
                            &text,
                            mode,
                            target_os.as_deref(),
                        );
                        let policy = self.config.policy;
                        prefix.set_efforts(policy.actor_effort, policy.review_effort);
                        prefix.progress.set_budget(max_steps);
                        prefix.progress.set_check_window(policy.check_window);
                        self.prefix = Some(prefix);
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
                            self.execute_streaming_turn(false).await?;
                        }
                    }
                }
                ClientEvent::VoiceBargeIn {
                    speech_start_ntp_ms,
                } => {
                    // Full-duplex human voice barge-in: immediately cancel any pending batch.
                    self.goal_completed = false;
                    self.origin_reference = EditReference::default();
                    self.idle_rejection = None;
                    self.selection.context_menu = false;
                    self.pending_inspect_summary = None;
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
                    batch_seq,
                    settled_in_ms,
                    results,
                } => {
                    // Empty turns have no command delta from which to learn a new batch ID.
                    if !self.last_turn_dsl.is_empty() && batch_seq != self.batch_seq {
                        tracing::warn!(
                            batch_seq,
                            expected = self.batch_seq,
                            "Ignoring stale receipts"
                        );
                        continue;
                    }
                    let mut interacted = false;
                    if let Some(prefix) = &mut self.prefix {
                        let ok_count = results.iter().filter(|r| r.ok).count();
                        let failed_count = results.len().saturating_sub(ok_count);
                        let errors: Vec<String> = results
                            .iter()
                            .filter_map(|r| {
                                r.error.as_ref().map(|e| format!("{}:{e}", r.command_id))
                            })
                            .collect();
                        let mut actions = std::mem::take(&mut self.last_turn_dsl);
                        let missing = actions
                            .iter()
                            .filter(|(id, ..)| !results.iter().any(|r| r.command_id == *id))
                            .count();
                        let has_failure = failed_count > 0 || !errors.is_empty() || missing > 0;
                        if !has_failure {
                            interacted = !actions.is_empty();
                            if let [.., (_, _, evidence), (_, _, last)] = actions.as_mut_slice()
                                && last.is_enter()
                            {
                                evidence.mark_submitted();
                            }
                            prefix.progress.observe_navigation_run(
                                actions.iter().map(|(_, line, _)| line.as_str()),
                            );
                            for sequence in actions.windows(3) {
                                let [(_, chord, _), (_, _, text), (_, submit, _)] = sequence else {
                                    continue;
                                };
                                if matches!(
                                    chord.to_ascii_lowercase().as_str(),
                                    "hotkey ctrl+l" | "hotkey cmd+l" | "hotkey command+l"
                                ) && matches!(
                                    submit.to_ascii_lowercase().as_str(),
                                    "press enter" | "press return"
                                ) {
                                    prefix.progress.address_submission(*text);
                                }
                            }
                        }
                        if !actions.is_empty() || has_failure {
                            self.unresolved_batch = has_failure.then_some(batch_seq);
                        }
                        let status_part = if results.is_empty() && actions.is_empty() {
                            "No commands dispatched".to_owned()
                        } else if !has_failure {
                            format!("{ok_count}/{} ok", results.len())
                        } else if missing > 0 {
                            format!(
                                "{ok_count}/{} ok, {missing} unacknowledged, errors=[{}]",
                                results.len(),
                                errors.join("; ")
                            )
                        } else if errors.is_empty() {
                            format!("{ok_count}/{} ok ({failed_count} failed)", results.len())
                        } else {
                            format!(
                                "{ok_count}/{} ok, errors=[{}]",
                                results.len(),
                                errors.join("; ")
                            )
                        };
                        let was_truncated = std::mem::take(&mut self.last_turn_truncated_count) > 0;
                        // Align dispatched commands with per-command execution receipts when
                        // command IDs match so failed/skipped actions are never logged as succeeded.
                        let summary = if actions.is_empty() {
                            status_part
                        } else {
                            let mut aborted = false;
                            let formatted_actions: Vec<String> = actions
                                .into_iter()
                                .map(|(id, dsl, evidence)| {
                                    match results.iter().find(|r| r.command_id == id) {
                                        Some(r) if r.ok && r.error.is_none() => {
                                            prefix.progress.acknowledge(evidence);
                                            if is_save_shortcut(&dsl) {
                                                prefix.note_save_attempt();
                                            }
                                            dsl
                                        }
                                        Some(r) => {
                                            aborted = true;
                                            match &r.error {
                                                Some(err) => format!("{dsl} [FAILED: {err}]"),
                                                None => format!("{dsl} [FAILED]"),
                                            }
                                        }
                                        None if aborted => format!("{dsl} [SKIPPED]"),
                                        None => format!("{dsl} [UNKNOWN]"),
                                    }
                                })
                                .collect();
                            let mut actions_str = formatted_actions.join("; ");
                            if was_truncated {
                                actions_str.push_str(" [truncated]");
                            }
                            format!("{actions_str} ({status_part})")
                        };
                        let app = self
                            .latest_action_ctx
                            .target_app
                            .as_deref()
                            .unwrap_or("unknown");
                        prefix.append_completed_step(app, &summary, settled_in_ms);
                        prefix.compact_if_due(16);
                        if has_failure {
                            self.goal_completed = false;
                            prefix.progress.require_readback();
                            prefix.escalate_effort();
                        } else {
                            prefix.reset_effort();
                        }
                    }
                    if !self.paused && !self.goal_completed {
                        self.execute_streaming_turn(interacted).await?;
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
                        prefix.progress.require_readback();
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
                            self.execute_streaming_turn(false).await?;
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
                outcome_signals: Vec::new(),
                model_calls: Vec::new(),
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
    async fn execute_streaming_turn(&mut self, interacted: bool) -> Result<(), TransportError> {
        if self.prefix.is_none() {
            return Ok(());
        }

        let frame = self.transport.try_take_screen_frame();
        let capture_ntp_ms = frame.as_ref().map_or(0, |f| f.capture_ntp_ms);
        let frame_generation = frame.as_ref().map_or(0, |f| f.frame_generation);
        let curr_webp = frame
            .as_ref()
            .map_or_else(Bytes::new, |f| f.webp_bytes.clone());
        let crop_webp = self.transport.try_take_cursor_crop().map(|c| c.webp_bytes);

        let prev_webp = self.prev_keyframe.as_ref().map(|(_, bytes)| bytes.clone());
        let is_act = self.prefix.as_ref().is_some_and(ConversationPrefix::is_act);
        let needs_review = self.runner.supports_review() && is_act;
        // A replay of a stamped pre-selection frame cannot establish focus.
        // For unstamped clients require another actual frame, not just a receipt.
        if !curr_webp.is_empty()
            && self
                .selection
                .from_ms
                .is_some_and(|at| at == 0 || capture_ntp_ms > at)
        {
            self.selection.from_ms = None;
        }
        let needs_distinct_view = self.idle_rejection == Some(Finding::CountUnconfirmed)
            || (self.idle_rejection.is_some() && !interacted)
            || self
                .prefix
                .as_ref()
                .is_some_and(|p| p.progress.awaiting_destination_view());
        // A reordered frame must neither release a read-back nor replace its comparison view.
        let fresh = !curr_webp.is_empty()
            && (!needs_review
                || !needs_distinct_view
                || self
                    .prev_keyframe
                    .as_ref()
                    .is_none_or(|(at, _)| *at == 0 || capture_ntp_ms > *at));
        let can_review = needs_review && fresh && self.selection.from_ms.is_none();
        let changed = match &prev_webp {
            Some(previous)
                if fresh && previous != &curr_webp && needs_review && needs_distinct_view =>
            {
                Some(verification::distinct_view(previous.clone(), curr_webp.clone()).await)
            }
            Some(previous) if fresh => Some(previous != &curr_webp),
            _ => None,
        };
        if can_review && changed == Some(true) {
            self.idle_rejection = None;
        }
        if let Some(prefix) = &mut self.prefix {
            if prefix.is_act() && !curr_webp.is_empty() && prefix.progress.needs_submission_view() {
                let frame = curr_webp.clone();
                if let Ok(Ok(view)) = tokio::task::spawn_blocking(move || {
                    skydive_copilot::kv_cache::ViewFingerprint::from_webp(&frame)
                })
                .await
                {
                    prefix.progress.record_submission_view(view);
                } else {
                    tracing::warn!("Submission outcome unavailable; not inferring a loop");
                }
            }
            prefix.progress.observe(changed);
        }
        if fresh {
            self.prev_keyframe = Some((capture_ntp_ms, curr_webp.clone()));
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
        let mut signals = Vec::new();
        let mut calls = Vec::new();
        let mut verdict = None;
        let retrying_rejection = self.idle_rejection.is_some();
        let redirect = self
            .prefix
            .as_mut()
            .and_then(|p| p.progress.take_redirect());
        if let Some(reason) = redirect {
            signals.push(reason);
            let prior = self.pending_inspect_summary.take().unwrap_or_default();
            self.pending_inspect_summary =
                Some(format!("{}\n{prior}", verification::intervention(reason)));
        } else if let Some(finding) = self.idle_rejection {
            self.pending_inspect_summary.get_or_insert_with(|| format!(
                "No new evidence since the last check. Inspect the requested result without repeating the edit. {}", finding.correction()
            ));
        } else if can_review
            && self.unresolved_batch.is_none()
            && self.pending_inspect_summary.is_none()
            && let Some(prefix) = self.prefix.as_mut()
            && prefix.progress.take_delivery_check()
        {
            // An inventory can redirect work, never approve a terminal command.
            let finding = verification::review(
                self.runner.as_ref(),
                prefix,
                Check::Delivery,
                &mut self.origin_reference,
                curr_webp.clone(),
                &mut calls,
            )
            .await;
            if matches!(
                finding.signal(),
                OutcomeSignal::WrongTarget | OutcomeSignal::Incomplete
            ) || finding == Finding::CountUnconfirmed
            {
                signals.push(finding.signal());
                self.pending_inspect_summary = Some(finding.correction().to_owned());
                verdict = Some(finding);
                self.idle_rejection = Some(finding);
            } else if finding.signal() == OutcomeSignal::ReviewUnavailable {
                signals.push(OutcomeSignal::ReviewUnavailable);
            }
        }

        for attempt in 0..2 {
            let Some(source) = self.prefix.as_ref() else {
                return Ok(());
            };
            let replanning = redirect.is_some()
                || verdict.is_some()
                || self.idle_rejection.is_some()
                || signals.contains(&OutcomeSignal::TerminalHeld)
                || signals.contains(&OutcomeSignal::InputHeld);
            let mut prefix = if replanning {
                source.replan_view()
            } else {
                source.clone()
            };
            // On an unchanged rejected view the first pass is already a retry.
            if retrying_rejection {
                prefix.escalate_effort();
            }
            let mut pending_claim = None;
            let mut held_input = None;
            let mut first_contact = None;
            self.last_turn_dsl.clear();
            self.last_turn_truncated_count = 0;
            let previous = if !curr_webp.is_empty()
                && let Some((original, check)) = self.origin_reference.for_repair()
            {
                prefix.compare_original(check);
                Some(original)
            } else {
                prev_webp.clone()
            };
            let tail = TemporalVisionBundle {
                prev_keyframe_webp: previous,
                curr_screen_webp: curr_webp.clone(),
                cursor_crop_2x_webp: crop_webp.clone(),
                inspect_summary: self.pending_inspect_summary.take(),
            };

            let (tx, mut rx) = mpsc::channel(32);
            let runner = Arc::clone(&self.runner);
            calls.push(ModelCall::Actor(prefix.reasoning_effort()));
            let turn_handle =
                tokio::spawn(async move { runner.stream_turn(&prefix, &tail, tx).await });
            let mut saw_inspect = false;
            let mut saw_non_inspect = false;
            let mut saw_mutating_action = false;
            let mut saw_nav_action = false;
            let mut saw_non_nav_edit = false;
            let mut challenged_terminal_reason: Option<String> = None;
            let mut truncated_text_tail: Option<String> = None;
            let mut mutating_action_count: usize = 0;
            let mut awaiting_run_dialog_enter = false;
            let mut saw_text_this_turn = false;
            let mut last_click: Option<(MouseButton, Option<Point>)> = None;
            let mut last_hotkey: Option<Vec<String>> = None;
            let mut batch_truncated = false;
            let mut truncated_commands_dropped = false;
            let mut parse_errors: Vec<String> = Vec::new();
            let mut completed_telemetry: Option<ServerEvent> = None;
            // A retry sees the same observation, not evidence that an earlier gap was fixed.
            let mut accepting_checkpoint = !signals.contains(&OutcomeSignal::PendingWork);

            while let Some(item) = rx.recv().await {
                match item {
                    StreamedTurnItem::Progress(state) => {
                        if accepting_checkpoint && let Some(prefix) = &mut self.prefix {
                            prefix.progress.report(state);
                            signals.push(OutcomeSignal::Checkpoint);
                            if prefix.progress.completion_conflict() {
                                signals.push(OutcomeSignal::PendingWork);
                            }
                            accepting_checkpoint = false;
                        }
                    }
                    StreamedTurnItem::Command(mut cmd) => {
                        if pending_claim.is_some() {
                            continue;
                        }
                        accepting_checkpoint = false;
                        if first_action_ms.is_none() {
                            first_action_ms = Some(
                                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                            );
                        }
                        // Hard guard: once a turn hits the per-turn mutation cap or crosses an
                        // app/window-launch boundary, drop speculative trailing commands so the
                        // model observes the settled screenshot before continuing.
                        if batch_truncated {
                            truncated_commands_dropped = true;
                            continue;
                        }
                        if is_act && self.selection.from_ms.is_some() && cmd.replaces_selection() {
                            if !signals.contains(&OutcomeSignal::InputHeld) {
                                signals.push(OutcomeSignal::InputHeld);
                            }
                            let message = "Replacement and subsequent input were withheld after a possible selection change. Check the target and selected range on the new screen. If correct, issue only the edit without reselecting; otherwise cancel the selection and refocus.";
                            if saw_non_inspect || saw_inspect {
                                self.pending_inspect_summary = Some(message.to_owned());
                            } else {
                                challenged_terminal_reason = Some(message.to_owned());
                            }
                            batch_truncated = true;
                            truncated_commands_dropped = true;
                            continue;
                        }
                        // Never send the Enter or speculative tail of a withheld submission.
                        if matches!(
                            cmd,
                            CommandBody::Text { .. } | CommandBody::TextElement { .. }
                        ) && let Some(prefix) = self.prefix.as_mut().filter(|p| p.is_act())
                        {
                            let evidence = ActionEvidence::from_command(&cmd);
                            let guard = if prefix.progress.blocks_replay(evidence) {
                                Some(OutcomeSignal::InputHeld)
                            } else {
                                prefix.progress.check_destination(evidence)
                            };
                            if let Some(reason) = guard {
                                if reason == OutcomeSignal::DestinationChanged
                                    && self.runner.supports_review()
                                {
                                    prefix
                                        .progress
                                        .record_destination_review(OutcomeSignal::Unverified);
                                }
                                if reason != OutcomeSignal::InputHeld {
                                    signals.push(reason);
                                }
                                signals.push(OutcomeSignal::InputHeld);
                                held_input = Some(reason);
                                batch_truncated = true;
                                continue;
                            }
                        }
                        // Hard guard: never accept a speculative `done` or `fail` in the same turn
                        // as mutating desktop actions; the client must execute and report receipts
                        // plus a fresh settled screenshot before the session may terminate.
                        let terminal =
                            matches!(cmd, CommandBody::Done { .. } | CommandBody::Fail { .. });
                        if terminal && (saw_mutating_action || saw_inspect) {
                            continue;
                        }
                        if terminal
                            && let Some(result) = verdict
                            && !verification::agrees(&cmd, result.signal())
                        {
                            if !signals.contains(&OutcomeSignal::TerminalHeld) {
                                signals.push(OutcomeSignal::TerminalHeld);
                            }
                            challenged_terminal_reason = Some(result.correction().to_owned());
                            continue;
                        }
                        if terminal
                            && needs_review
                            && (!can_review || self.idle_rejection.is_some())
                        {
                            if !signals.contains(&OutcomeSignal::TerminalHeld) {
                                signals.push(OutcomeSignal::TerminalHeld);
                                signals.push(if can_review {
                                    OutcomeSignal::Unverified
                                } else {
                                    OutcomeSignal::ReviewUnavailable
                                });
                            }
                            challenged_terminal_reason = Some(
                                "A fresh observation of the actual result or limitation is required. Use a targeted read-only check; do not replay the edit.".to_owned()
                            );
                            continue;
                        }
                        if let CommandBody::Fail { ref reason } = cmd {
                            if !can_review && attempt == 0 && self.fail_challenge_count == 0 {
                                self.fail_challenge_count += 1;
                                let review = self
                                    .prefix
                                    .as_ref()
                                    .map_or("", |p| p.progress.refusal_review());
                                challenged_terminal_reason = Some(format!(
                                    "Guard: you emitted `fail` ({reason}). {review} If the task is genuinely impossible, emit `fail` again now; otherwise recover without bypassing permissions."
                                ));
                                continue;
                            }
                        } else if matches!(cmd, CommandBody::Done { .. }) {
                            if self
                                .prefix
                                .as_ref()
                                .is_some_and(|p| p.progress.blocks_completion(can_review))
                            {
                                if !signals.contains(&OutcomeSignal::TerminalHeld) {
                                    signals.push(OutcomeSignal::TerminalHeld);
                                }
                                challenged_terminal_reason = Some(
                                    "Guard: outstanding requirements or a barrier conflict with completion. Check the latest evidence and update the progress report. Verify each requested output before declaring success.".to_owned()
                                );
                                continue;
                            }
                            if attempt == 0
                                && let Some(batch) = self.unresolved_batch
                            {
                                challenged_terminal_reason = Some(format!(
                                    "Guard: batch {batch} failed or has missing receipts. Check the current screen for the requested outcome, including partial effects. Do not blindly repeat input. Emit `done` only if the goal is visibly satisfied; otherwise verify or recover the remaining work."
                                ));
                                continue;
                            }
                            if !can_review
                                && attempt == 0
                                && self.total_mutating_actions_emitted == 0
                                && self.zero_action_done_challenge_count == 0
                            {
                                self.zero_action_done_challenge_count += 1;
                                challenged_terminal_reason = Some(
                                    "Guard: you emitted `done` without performing any desktop action yet. Inspect the screenshot carefully: either perform the required actions to fulfill the user's request, or if the task is impossible/unsupported, emit `fail \"<reason>\"` instead of `done`. Emit `done` again ONLY if the goal was already completely satisfied on the initial screen."
                                        .to_owned(),
                                );
                                continue;
                            }
                            if !can_review
                                && attempt == 0
                                && self.last_turn_nav_only_count > 0
                                && self.nav_done_challenge_count == 0
                            {
                                self.nav_done_challenge_count += 1;
                                challenged_terminal_reason = Some(
                                    "Guard: the previous turn only opened/navigated to a URL, app, or settings page without changing any setting or saving any file. Inspect the current screenshot and perform the requested change (and verify/save it) before emitting `done`; emit `done` again ONLY if the goal was literally just opening that page."
                                        .to_owned(),
                                );
                                continue;
                            }
                        }
                        // Deduplicate consecutive near-identical clicks (prevents menu open/close
                        // self-cancellation) and non-repeatable hotkeys (e.g. double ctrl+shift+t).
                        if let CommandBody::Click { button, point } = &cmd
                            && let Some(prev) = last_click
                            && is_near_duplicate_click(prev, *button, *point)
                        {
                            continue;
                        }
                        if let CommandBody::Hotkey { keys } = &cmd {
                            let norm = normalize_hotkey(keys);
                            if let Some(prev) = &last_hotkey
                                && *prev == norm
                                && !is_repeatable_hotkey(&norm)
                            {
                                continue;
                            }
                        }
                        let is_mutating = matches!(
                            cmd,
                            CommandBody::Click { .. }
                                | CommandBody::ClickElement { .. }
                                | CommandBody::Drag { .. }
                                | CommandBody::Scroll { .. }
                                | CommandBody::Text { .. }
                                | CommandBody::TextElement { .. }
                                | CommandBody::FocusElement { .. }
                                | CommandBody::Press { .. }
                                | CommandBody::Hotkey { .. }
                                | CommandBody::OpenApp { .. }
                                | CommandBody::FocusApp { .. }
                                | CommandBody::OpenUri { .. }
                        );
                        let mut text_truncated_here = false;
                        let mut action_cost: usize = 0;
                        if is_mutating {
                            if mutating_action_count >= MAX_MUTATING_ACTIONS_PER_TURN {
                                batch_truncated = true;
                                truncated_commands_dropped = true;
                                continue;
                            }
                            let remaining = MAX_MUTATING_ACTIONS_PER_TURN - mutating_action_count;
                            action_cost = match &mut cmd {
                                CommandBody::Scroll { dy, dx } => {
                                    *dy = (*dy).clamp(-MAX_SCROLL_NOTCHES, MAX_SCROLL_NOTCHES);
                                    *dx = (*dx).clamp(-MAX_SCROLL_NOTCHES, MAX_SCROLL_NOTCHES);
                                    1
                                }
                                CommandBody::Text { content }
                                | CommandBody::TextElement { content, .. } => {
                                    let (cost, was_trunc) = cap_text_separators(content, remaining);
                                    if was_trunc {
                                        text_truncated_here = true;
                                        truncated_commands_dropped = true;
                                        if content.is_empty() {
                                            batch_truncated = true;
                                            continue;
                                        }
                                        let tail: String = content
                                            .chars()
                                            .rev()
                                            .take(40)
                                            .collect::<String>()
                                            .chars()
                                            .rev()
                                            .collect();
                                        truncated_text_tail = Some(tail);
                                    }
                                    cost
                                }
                                _ => 1,
                            };
                        }
                        if matches!(cmd, CommandBody::Inspect) {
                            // Throttle redundant `inspect` emissions within the same streamed turn.
                            if saw_inspect {
                                continue;
                            }
                            // Hard guard: suppress consecutive inspect-only loops after 2 turns.
                            if self.consecutive_inspect_turns >= 2 {
                                saw_inspect = true;
                                self.pending_inspect_summary = Some(
                                    "Guard: consecutive inspect limit reached. Rely on the current desktop screenshot and previously returned UIA nodes; perform the next action or emit `done` now."
                                        .to_owned(),
                                );
                                continue;
                            }
                        }
                        let (decision, maybe_check_id) = self
                            .guardian
                            .evaluate_and_register(&cmd, &self.latest_action_ctx);
                        match decision.outcome {
                            SafetyOutcome::Allowed => {
                                if terminal && can_review && verdict.is_none() {
                                    pending_claim = Some(cmd);
                                    continue;
                                }
                                // Only update per-turn & session accounting after Guardian allows
                                // the command; blocked/held commands must never count as executed.
                                match &cmd {
                                    CommandBody::Click { button, point } => {
                                        last_click = Some((*button, *point));
                                        last_hotkey = None;
                                    }
                                    CommandBody::Hotkey { keys } => {
                                        last_hotkey = Some(normalize_hotkey(keys));
                                        last_click = None;
                                    }
                                    CommandBody::Sleep { .. }
                                    | CommandBody::Move { .. }
                                    | CommandBody::Label { .. }
                                    | CommandBody::Box { .. }
                                    | CommandBody::Ink { .. } => {}
                                    _ => {
                                        last_click = None;
                                        last_hotkey = None;
                                    }
                                }
                                if matches!(cmd, CommandBody::Inspect) {
                                    saw_inspect = true;
                                } else {
                                    saw_non_inspect = true;
                                }
                                if matches!(cmd, CommandBody::Move { .. }) {
                                    self.total_mutating_actions_emitted =
                                        self.total_mutating_actions_emitted.saturating_add(1);
                                }
                                if is_mutating {
                                    if is_act {
                                        self.selection.dispatched(&cmd, capture_ntp_ms);
                                    }
                                    if !saw_mutating_action {
                                        // A later click may already target a different surface.
                                        first_contact = match &cmd {
                                            CommandBody::Click { point, .. } => *point,
                                            CommandBody::Drag { from, .. } => Some(*from),
                                            _ => None,
                                        };
                                    }
                                    if replanning
                                        && !signals.contains(&OutcomeSignal::RecoveryAction)
                                    {
                                        signals.push(OutcomeSignal::RecoveryAction);
                                    }
                                    mutating_action_count += action_cost;
                                    self.total_mutating_actions_emitted = self
                                        .total_mutating_actions_emitted
                                        .saturating_add(action_cost);
                                    saw_mutating_action = true;
                                    match &cmd {
                                        CommandBody::Text { content }
                                        | CommandBody::TextElement { content, .. } => {
                                            saw_text_this_turn = true;
                                            if content.contains("://")
                                                || content
                                                    .to_ascii_lowercase()
                                                    .starts_with("shell:")
                                            {
                                                saw_nav_action = true;
                                                saw_non_nav_edit = false;
                                            } else {
                                                saw_non_nav_edit = true;
                                            }
                                        }
                                        CommandBody::OpenApp { .. }
                                        | CommandBody::FocusApp { .. }
                                        | CommandBody::OpenUri { .. } => {
                                            saw_nav_action = true;
                                            saw_non_nav_edit = false;
                                        }
                                        CommandBody::Hotkey { keys }
                                            if is_run_dialog_hotkey(keys)
                                                || is_window_launch_hotkey(keys)
                                                || is_address_bar_hotkey(keys) =>
                                        {
                                            saw_nav_action = true;
                                            saw_non_nav_edit = false;
                                        }
                                        CommandBody::Press { key }
                                            if saw_nav_action
                                                && (key.eq_ignore_ascii_case("enter")
                                                    || key.eq_ignore_ascii_case("return")) => {}
                                        _ => saw_non_nav_edit = true,
                                    }
                                }
                                let triggers_boundary_after_emit = text_truncated_here
                                    || match &cmd {
                                        CommandBody::OpenApp { .. }
                                        | CommandBody::FocusApp { .. }
                                        | CommandBody::OpenUri { .. } => true,
                                        CommandBody::Hotkey { keys }
                                            if is_window_launch_hotkey(keys) =>
                                        {
                                            true
                                        }
                                        CommandBody::Hotkey { keys }
                                            if is_run_dialog_hotkey(keys) =>
                                        {
                                            awaiting_run_dialog_enter = true;
                                            false
                                        }
                                        CommandBody::Press { key }
                                            if (awaiting_run_dialog_enter
                                                || saw_text_this_turn)
                                                && (key.eq_ignore_ascii_case("enter")
                                                    || key.eq_ignore_ascii_case("return")) =>
                                        {
                                            true
                                        }
                                        _ => false,
                                    };
                                self.emit_ready_command(cmd, capture_ntp_ms, frame_generation)
                                    .await?;
                                if triggers_boundary_after_emit || terminal {
                                    batch_truncated = true;
                                }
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
                                let check_id = maybe_check_id
                                    .unwrap_or_else(|| format!("chk-{}", self.batch_seq));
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
                        if parse_errors.len() < 3 {
                            parse_errors.push(err.to_string());
                        }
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
                        completed_telemetry = Some(ServerEvent::TelemetryFrame {
                            frame_id: self.frame_seq,
                            outcome_signals: Vec::new(),
                            model_calls: Vec::new(),
                            capture_to_first_action_ms: first_ms,
                            ttft_ms,
                            cached_input_tokens: usage.cached_input_tokens,
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            stage_timings: Some(stage_timings),
                        });
                    }
                }
            }

            let upstream_err = match turn_handle.await {
                Ok(Err(err)) => Some(err.to_string()),
                _ => None,
            };

            if needs_review && saw_mutating_action {
                self.origin_reference
                    .capture_once(can_review.then(|| curr_webp.clone()), first_contact)
                    .await;
            }

            if let Some(err_msg) = upstream_err {
                if let Some(ev) = completed_telemetry {
                    self.transport.send_event(ev).await?;
                }
                self.transport
                    .send_event(ServerEvent::Error {
                        code: "upstream_error".to_owned(),
                        reason: "copilot_stream_failed".to_owned(),
                        message: err_msg,
                    })
                    .await?;
                break;
            }

            if let Some(reason) = held_input {
                let mut message = verification::intervention(reason);
                if reason == OutcomeSignal::DestinationChanged
                    && can_review
                    && let Some(prefix) = &mut self.prefix
                {
                    // Drain the actor first. A scope decision cannot approve a terminal claim.
                    let scope = verification::review(
                        self.runner.as_ref(),
                        prefix,
                        Check::Destination,
                        &mut self.origin_reference,
                        curr_webp.clone(),
                        &mut calls,
                    )
                    .await
                    .signal();
                    prefix.progress.record_destination_review(scope);
                    match scope {
                        OutcomeSignal::WrongTarget => {
                            signals.push(scope);
                            message = "The proposed separate save was not sent. The goal calls for changes inside the original document. Verify its identity and preserve unrelated content; do not substitute a copy.";
                        }
                        OutcomeSignal::Verified => {
                            message = "The separate output appears intended. Nothing was submitted. Verify the destination before proposing the save again, and preserve the original.";
                        }
                        _ => {
                            signals.push(if scope == OutcomeSignal::Unverified {
                                scope
                            } else {
                                OutcomeSignal::ReviewUnavailable
                            });
                            message = "The intended destination is unclear. The input was not sent. Check the source and destination without writing, or ask for clarification.";
                        }
                    }
                }
                if saw_non_inspect || saw_inspect {
                    self.pending_inspect_summary = Some(message.to_owned());
                } else {
                    challenged_terminal_reason = Some(message.to_owned());
                }
            }

            if let Some(claim) = pending_claim {
                let prefix = self
                    .prefix
                    .as_mut()
                    .expect("only live Act sessions stage claims");
                let check =
                    if prefix.progress.requires_readback() || self.unresolved_batch.is_some() {
                        Check::Readback
                    } else {
                        Check::Completion
                    };
                let finding = verification::review(
                    self.runner.as_ref(),
                    prefix,
                    check,
                    &mut self.origin_reference,
                    curr_webp.clone(),
                    &mut calls,
                )
                .await;
                let result = finding.signal();
                signals.push(result);
                verdict = Some(finding);
                if verification::agrees(&claim, result) {
                    self.emit_ready_command(claim, capture_ntp_ms, frame_generation)
                        .await?;
                    saw_non_inspect = true;
                } else {
                    signals.push(OutcomeSignal::TerminalHeld);
                    if matches!(
                        result,
                        OutcomeSignal::Incomplete
                            | OutcomeSignal::WrongTarget
                            | OutcomeSignal::Unverified
                    ) {
                        self.idle_rejection = Some(finding);
                    }
                    challenged_terminal_reason = Some(finding.correction().to_owned());
                }
            }

            if saw_inspect && !saw_non_inspect {
                self.consecutive_inspect_turns = self.consecutive_inspect_turns.saturating_add(1);
            } else if saw_non_inspect {
                self.consecutive_inspect_turns = 0;
                self.last_turn_nav_only_count = u8::from(saw_nav_action && !saw_non_nav_edit);
                if truncated_commands_dropped {
                    self.last_turn_truncated_count += 1;
                    if self.pending_inspect_summary.is_none() {
                        let msg = if let Some(tail) = truncated_text_tail {
                            format!(
                                "Guard: multi-cell/line text payload was truncated after `{tail}` at the per-turn batch limit. Inspect the updated screenshot and continue from the next cell or line."
                            )
                        } else {
                            "Guard: trailing speculative commands in the previous turn were truncated at a batch/window boundary. Inspect the updated screenshot before issuing the next atomic actions."
                                .to_owned()
                        };
                        self.pending_inspect_summary = Some(msg);
                    }
                }
            } else if let Some(challenge) = challenged_terminal_reason {
                // First `fail`, zero-action `done`, or premature post-navigation `done` challenged
                // in-turn: escalate effort and re-run once immediately without wasting a WAIT step.
                if let Some(prefix) = &mut self.prefix {
                    prefix.escalate_effort();
                }
                self.pending_inspect_summary = Some(challenge);
                // Another pass on the same frame cannot reveal the selection.
                let awaiting_selection = is_act && self.selection.from_ms.is_some();
                let repeated_claim =
                    retrying_rejection && signals.contains(&OutcomeSignal::TerminalHeld);
                if attempt == 0 && !awaiting_selection && !repeated_claim {
                    continue;
                }
            } else {
                // Model emitted zero valid DSL commands (prose or malformed DSL). Escalate
                // reasoning effort and retry once immediately within this turn instead of
                // returning an empty turn that forces the client into a wasted WAIT cycle.
                if let Some(prefix) = &mut self.prefix {
                    prefix.escalate_effort();
                }
                let err_hint = if parse_errors.is_empty() {
                    "empty output".to_owned()
                } else {
                    parse_errors.join("; ")
                };
                self.pending_inspect_summary = Some(format!(
                    "Previous output contained no valid DSL commands ({err_hint}). Emit ONLY raw valid DSL lines (e.g. `click left 500,500`, `text \"...\"`, `hotkey ctrl+s`, `done \"...\"`) with zero prose or markdown."
                ));
                if attempt == 0 {
                    continue;
                }
            }

            if let Some(ServerEvent::TelemetryFrame {
                outcome_signals,
                model_calls,
                ..
            }) = &mut completed_telemetry
            {
                *outcome_signals = signals;
                *model_calls = calls;
            }
            if let Some(ev) = completed_telemetry {
                self.transport.send_event(ev).await?;
            }
            break;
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
        if matches!(cmd, CommandBody::Done { .. } | CommandBody::Fail { .. }) {
            self.goal_completed = true;
            self.origin_reference = EditReference::default();
            self.idle_rejection = None;
        }
        if let Some(line) = compact_dsl_for_history(&cmd) {
            self.last_turn_dsl
                .push((cmd_id.clone(), line, ActionEvidence::from_command(&cmd)));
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
