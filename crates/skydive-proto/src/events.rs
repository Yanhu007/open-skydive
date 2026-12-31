//! Control-plane JSON events exchanged between `skydive-server` and `skydive-client`.

use serde::{Deserialize, Serialize};

use crate::dsl::CommandBody;
use crate::types::{CoordMode, ExecutionMode, Point, ReasoningEffort, ServerMode};

/// Capabilities advertised when a session is created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct SessionCapabilities {
    /// Supported coordinate space for model-emitted commands.
    pub coord_mode: CoordMode,
    /// Whether mid-flight steering preemption is enabled.
    pub supports_steer: bool,
    /// Whether on-screen overlay/teaching primitives are enabled.
    pub supports_annotations: bool,
    /// Whether `SharedMemoryDescriptor` local frame transport is available.
    pub supports_shm_frames: bool,
    /// Whether this peer can consume audio directly. Local STT sends control events, not Opus.
    #[serde(default)]
    pub supports_voice: bool,
}

impl Default for SessionCapabilities {
    fn default() -> Self {
        Self {
            coord_mode: CoordMode::Normalized1000,
            supports_steer: true,
            supports_annotations: true,
            supports_shm_frames: false,
            supports_voice: false,
        }
    }
}

/// Lifecycle operation for a streamed command update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandUpdateOp {
    /// Command parsing has begun.
    Begin,
    /// Incremental update for an in-progress command.
    Delta,
    /// Command is complete, Tier-1 validated, and ready for immediate execution.
    Ready,
    /// Retire the enclosing batch and all older batches, including queued `ready` updates.
    Cancelled,
}

/// A single streamed command update inside `computer.commands`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandUpdate {
    /// Streaming operation kind.
    pub op: CommandUpdateOp,
    /// Unique command identifier, or an informational batch label for `cancelled`.
    pub id: String,
    /// Capture timestamp, or the speech onset for a voice cancellation (`0` if absent).
    pub input_video_capture_ntp_ms: u64,
    /// Display/topology frame generation echoed from the motivating screen frame (`0` = unversioned).
    #[serde(default)]
    pub frame_generation: u64,
    /// Parsed command body (present for `ready` and optionally `begin`/`delta`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandBody>,
}

/// Guardian safety evaluation tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SafetyTier {
    /// Synchronous `< 2 ms` deterministic rule/AX probe.
    #[serde(rename = "1")]
    Tier1 = 1,
    /// Parallel minimal-effort Terra safety classifier + human approval gate.
    #[serde(rename = "2")]
    Tier2 = 2,
}

/// Outcome of a Guardian safety check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyOutcome {
    /// Action is safe to execute immediately.
    Allowed,
    /// Action is hard-blocked by policy.
    Blocked,
    /// Action requires explicit user or Host approval before proceeding.
    ConfirmRequired,
    /// Check was cancelled (e.g. session stopped or steered away).
    Cancelled,
}

/// Local target to bind before offering a one-shot repeat. Never carries typed content.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepeatTarget {
    Focused,
    Click { point: Point },
}

impl RepeatTarget {
    pub const fn for_command(command: &CommandBody) -> Option<Self> {
        match command {
            CommandBody::Press { .. } | CommandBody::Hotkey { .. } | CommandBody::Text { .. } => {
                Some(Self::Focused)
            }
            CommandBody::Click {
                point: Some(point), ..
            } => Some(Self::Click { point: *point }),
            _ => None,
        }
    }
}

/// Scope for an `inspect` accessibility query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InspectScope {
    /// Only the currently focused UI control.
    Focused,
    /// Interactive controls in the frontmost application window.
    FrontmostWindow,
    /// Element under a specific screen coordinate.
    Point,
}

/// Why a passive observation finished. Neither trigger implies task readiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassiveWaitTrigger {
    SettledChange,
    Deadline,
}

/// Local observation timing, before any remaining model stream or frame publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassiveWaitTiming {
    pub budget_ms: u32,
    pub observed_ms: u32,
    pub trigger: PassiveWaitTrigger,
    pub refreshed_after_stream: bool,
}

/// 12-stage end-to-end latency breakdown (`AVASTiming`-style) anchored to `capture_ntp_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StageTimings {
    /// Capture timestamp (Unix ms) of the observation frame motivating this turn.
    pub capture_ntp_ms: u64,
    /// OS screen capture acquisition duration (ms).
    pub capture_ms: u32,
    /// Frame downscale + WebP encoding duration (ms).
    pub encode_ms: u32,
    /// Capture-to-server-turn-start queueing & transport latency (ms).
    pub queue_ms: u32,
    /// Upstream WS/HTTP connect latency (`0` on pre-warmed socket reuse) (ms).
    pub transport_connect_ms: u32,
    /// Request send to first upstream token delta (`sendToFirstToken`) (ms).
    pub send_to_first_token_ms: u32,
    /// Duration streaming tokens from first token delta to turn completion (ms).
    pub between_tokens_ms: u32,
    /// Turn start to first parsed complete DSL line (`line_ready`) (ms).
    pub line_ready_ms: u32,
    /// Total `capture_ntp_ms -> first ready command` latency (`captureToReady`) (ms).
    pub capture_to_ready_ms: u32,
    /// Client receive-to-OS-injection queueing wait (`waitToInject`) (ms).
    pub wait_to_inject_ms: u32,
    /// Cumulative OS input execution time across commands in the turn (ms).
    pub exec_ms: u32,
    /// Adaptive `16x16` visual settlement wait after execution (ms).
    pub settle_ms: u32,
    /// Optional `speech_end -> first_action` latency in milliseconds.
    /// Negative values indicate "Act While You Speak" where execution began from a partial clause
    /// before the user finished speaking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech_end_to_first_action_ms: Option<i64>,
    /// Time to an early observation boundary without a provider completion.
    /// Zero usage and TTFT on this frame mean unavailable, not a free request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_cutoff_ms: Option<u32>,
    /// Filled locally for a completed wait-only turn, not by the upstream runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passive_wait: Option<PassiveWaitTiming>,
}

/// Ordered logical calls within one observation, not network transport retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", content = "effort", rename_all = "snake_case")]
pub enum ModelCall {
    Actor(ReasoningEffort),
    Delivery(ReasoningEffort),
    Destination(ReasoningEffort),
    Completion(ReasoningEffort),
}

/// Non-sensitive decision markers. Never include model text, filenames or addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeSignal {
    /// A valid progress report preceded the first command.
    Checkpoint,
    /// The report still lists outstanding work.
    PendingWork,
    /// Repeated selection and navigation without an edit.
    NavigationLoop,
    /// A substantial input or a submitted query recurred across several turns.
    RepeatedInput,
    /// A replay or a conflicting destination and its dependent tail were withheld.
    InputHeld,
    /// Multiple different web hosts were submitted in a short window.
    SiteDrift,
    /// A save operation named a different document.
    DestinationChanged,
    /// A clean observation-only verification agreed with the requested outcome.
    Verified,
    /// The request cannot be met under its stated constraints.
    Unsupported,
    /// The target of the observed work is inconsistent with the request.
    WrongTarget,
    /// There is visible work left to do.
    Incomplete,
    /// The current view does not establish the result.
    Unverified,
    /// A read-only reviewer did not return exactly one valid verdict.
    ReviewUnavailable,
    /// A proposed terminal command was not sent to the client.
    TerminalHeld,
    /// A recovery pass emitted a non-terminal desktop action.
    RecoveryAction,
}

/// Maximum raw attachment size allowed in `history_blobs` / `memory.attachment.chunk` (8 MiB).
pub const MAX_MEMORY_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;

/// A single compact long-horizon history entry returned by `memory.history.page`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryHistoryEntry {
    /// Monotonic local history row ID.
    pub id: u64,
    /// Session identifier that produced this entry.
    pub session_id: String,
    /// Step index inside the session.
    pub step_index: u32,
    /// Frontmost application observed.
    pub app_name: String,
    /// Deterministic compact step outcome summary.
    pub summary: String,
    /// Unix timestamp in milliseconds.
    pub created_at_ms: u64,
}

/// Events sent from `skydive-server` to `skydive-client`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ServerEvent {
    /// Initial handshake confirming session creation.
    #[serde(rename = "session.created")]
    SessionCreated {
        /// Unique session identifier.
        session_id: String,
        /// Whether running as local Sidecar or remote server.
        server_mode: ServerMode,
        /// Upstream model identifier (e.g. `gpt-6.1-terra`).
        model: String,
        /// Negotiated session capabilities.
        capabilities: SessionCapabilities,
    },
    /// Acknowledges receipt of a user or host instruction.
    #[serde(rename = "input.accepted")]
    InputAccepted {
        /// Client-assigned idempotency event ID.
        client_event_id: String,
        /// Server-assigned submission ID.
        submission_id: String,
    },
    /// Streamed micro-action command updates.
    #[serde(rename = "computer.commands")]
    ComputerCommands {
        /// Monotonic command batch sequence number.
        batch_seq: u64,
        /// Ordered command updates.
        updates: Vec<CommandUpdate>,
    },
    /// Updates the floating HUD status label.
    #[serde(rename = "computer.label.updated")]
    ComputerLabelUpdated {
        /// Label identifier.
        label_id: String,
        /// Human-readable status text.
        title: String,
    },
    /// Signals that a Guardian safety check has started.
    #[serde(rename = "computer.safety.started")]
    ComputerSafetyStarted {
        /// Unique safety check identifier.
        check_id: String,
        /// Evaluation tier.
        tier: SafetyTier,
        /// Target coordinate for near-cursor `GuardianCard` placement.
        #[serde(skip_serializing_if = "Option::is_none")]
        target_point: Option<Point>,
    },
    /// Reports the result of a Guardian safety check.
    #[serde(rename = "computer.safety.finished")]
    ComputerSafetyFinished {
        /// Unique safety check identifier.
        check_id: String,
        /// Evaluation tier.
        tier: SafetyTier,
        /// Policy outcome.
        outcome: SafetyOutcome,
        /// Concise user-facing explanation.
        explanation: String,
        /// A disputed repeat permits only one approval on the same local target.
        #[serde(skip_serializing_if = "Option::is_none")]
        repeat_target: Option<RepeatTarget>,
    },
    /// Requests an immediate AX/UIA accessibility snapshot from the client.
    #[serde(rename = "computer.inspect.started")]
    ComputerInspectStarted {
        /// Inspection request identifier.
        id: String,
        /// Requested inspection scope.
        scope: InspectScope,
    },
    /// Per-turn latency and KV-cache token telemetry.
    #[serde(rename = "telemetry.frame")]
    TelemetryFrame {
        /// The batch sequence for this turn's observation, not the display generation.
        frame_id: u64,
        /// End-to-end `capture -> first action` latency in milliseconds.
        capture_to_first_action_ms: u64,
        /// Upstream model time-to-first-token in milliseconds.
        ttft_ms: u64,
        /// Prompt-cached input tokens.
        cached_input_tokens: u64,
        /// Total input tokens.
        input_tokens: u64,
        /// Output tokens generated.
        output_tokens: u64,
        /// Evidence and guard decisions, including any in-turn retry.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outcome_signals: Vec<OutcomeSignal>,
        /// Role and request effort, without prompts or model-generated text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        model_calls: Vec<ModelCall>,
        /// Optional 12-stage `AVASTiming`-style span breakdown anchored to `capture_ntp_ms`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage_timings: Option<StageTimings>,
    },
    /// Requests a page of local `SQLite` long-horizon history entries (`memory.history.request`).
    #[serde(rename = "memory.history.request")]
    MemoryHistoryRequest {
        /// Request correlation identifier.
        request_id: String,
        /// Exclusive starting history ID cursor (`0` starts from oldest/newest page).
        cursor: u64,
        /// Maximum entries requested in one page.
        page_size: u16,
    },
    /// Requests chunked retrieval of an encrypted local attachment (`<= 8 MiB`).
    #[serde(rename = "memory.attachment.request")]
    MemoryAttachmentRequest {
        /// Request correlation identifier.
        request_id: String,
        /// Attachment identifier in local `history_blobs`.
        attachment_id: String,
    },
    /// Recoverable or fatal protocol error.
    #[serde(rename = "error")]
    Error {
        /// Machine-readable error code.
        code: String,
        /// Short reason category.
        reason: String,
        /// Human-readable error message.
        message: String,
    },
    /// Clean session termination notification.
    #[serde(rename = "session.closed")]
    SessionClosed {
        /// Machine-readable close code.
        code: String,
        /// Short close reason.
        reason: String,
        /// Human-readable summary.
        message: String,
    },
}

impl ServerEvent {
    /// Highest retired batch in a cancellation notification. IDs inside it are informational.
    pub fn cancelled_batch(&self) -> Option<u64> {
        match self {
            Self::ComputerCommands { batch_seq, updates }
                if updates.iter().any(|u| u.op == CommandUpdateOp::Cancelled) =>
            {
                Some(*batch_seq)
            }
            _ => None,
        }
    }
}

/// Execution timing metrics for a single dispatched command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommandTiming {
    /// Time spent waiting in local queue before dispatch (ms).
    pub queued_ms: u32,
    /// Time spent executing the OS input/annotation call (ms).
    pub exec_ms: u32,
}

/// A measured position on one specific observation, never a predicted click target.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackedTarget {
    pub capture_ntp_ms: u64,
    pub frame_generation: u64,
    pub display_id: u16,
    pub point: Point,
    /// Normalized display units per second.
    pub velocity: Point,
    /// Continuous, pixel-confirmed rest after motion, not evidence of UI readiness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stationary_ms: Option<u32>,
}

/// Minimum uninterrupted rest before a moving patch can become a fixed observation.
pub const TRACK_REST_MS: u64 = 200;

/// Image-space feedback on a completed drag. The endpoint is the requested
/// pointer destination, not proof that an object arrived there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DragFeedback {
    pub capture_ntp_ms: u64,
    pub frame_generation: u64,
    pub display_id: u16,
    pub from: Point,
    pub to: Point,
    pub observed: Point,
    /// A separate match for the patch at the original destination, if distinctive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Point>,
}

/// Per-command execution outcome reported back to `skydive-server`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandExecutionResult {
    /// Command identifier from `CommandUpdate.id`.
    pub command_id: String,
    /// Whether execution succeeded.
    pub ok: bool,
    /// Adjusted coordinate if `< 1 ms` AX/UIA magnetic snap moved the click point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapped_point: Option<Point>,
    /// Present on the final result only while a live track is still valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked_target: Option<TrackedTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drag_feedback: Option<DragFeedback>,
    /// Error description if `ok == false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Execution timing breakdown.
    pub timing: CommandTiming,
}

/// Reason why a speculative command batch was aborted locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NackReason {
    /// Untagged physical mouse or keyboard input from the human user.
    HumanTakeover,
    /// Active foreground window PID changed unexpectedly mid-batch.
    WindowChanged,
    /// A modal dialog or major screen transition (`>= 35%` dirty tiles) appeared.
    ModalDetected,
    /// Local Guardian Tier-1 policy denied the action.
    GuardianDenied,
    /// Command referenced an outdated screen frame.
    StaleFrame,
}

/// Integer pixel bounding box for accessibility nodes and window frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RectPx {
    /// Left edge in logical pixels.
    pub x: i32,
    /// Top edge in logical pixels.
    pub y: i32,
    /// Width in logical pixels.
    pub width: u32,
    /// Height in logical pixels.
    pub height: u32,
}

/// Concise interactive UI element returned by `computer.inspect.result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractiveNode {
    /// Accessibility role (e.g. `AXButton`, `Button`, `Edit`, `MenuItem`).
    pub role: String,
    /// Visible label or title.
    pub name: String,
    /// Element bounding box in display logical pixels.
    pub bounds: RectPx,
    /// Whether the element is currently enabled for interaction.
    pub enabled: bool,
    /// Whether the element is a secure password input field.
    pub is_password: bool,
}

/// Duration scope for a user/host approval decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    /// Approve only this single action.
    #[default]
    Once,
    /// Approve matching actions for the remainder of the session.
    Session,
}

/// Events sent from `skydive-client` to `skydive-server`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ClientEvent {
    /// Submits a new goal, mid-flight steering refinement, or incremental streaming voice clause.
    #[serde(rename = "input.text.append")]
    InputTextAppend {
        /// Client-assigned idempotency event ID.
        client_event_id: String,
        /// Submission identifier.
        submission_id: String,
        /// User or host natural-language instruction.
        text: String,
        /// Observation metadata is never part of the instruction matched by the instant router.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desktop_state: Option<String>,
        /// Act vs. visual guide mode.
        mode: ExecutionMode,
        /// If `true`, refine the current goal and preempt unexecuted commands from its old batch.
        steer: bool,
        /// Interim speech is preview-only. A final input is required to commit a goal.
        #[serde(default)]
        partial: bool,
        /// The submitting executor explicitly supports scoped pointer tracking and cue-gated input.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        visual_control: bool,
        /// Optional target OS identifier (`"windows"`, `"linux"`, `"macos"`) for cross-OS remote sessions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_os: Option<String>,
        /// Optional client turn limit for planning. The client remains the enforcer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_steps: Option<u32>,
    },
    /// Signals that the user began speaking again (full-duplex barge-in), cancelling pending
    /// queued actions immediately so the new voice instruction takes priority.
    #[serde(rename = "voice.barge_in")]
    VoiceBargeIn {
        /// Speech onset timestamp in Unix milliseconds.
        speech_start_ntp_ms: u64,
    },
    /// Reports execution outcomes and visual settlement duration for a batch.
    #[serde(rename = "computer.command.results")]
    ComputerCommandResults {
        /// Batch sequence number being acknowledged.
        batch_seq: u64,
        /// Visual settlement wait duration in milliseconds.
        settled_in_ms: u32,
        /// Per-command outcomes.
        results: Vec<CommandExecutionResult>,
    },
    /// Aborts remaining commands in a batch and triggers immediate re-observation.
    #[serde(rename = "computer.input.nack")]
    ComputerInputNack {
        /// Batch sequence number that was aborted.
        batch_seq: u64,
        /// First command ID that was NOT executed.
        aborted_from_command_id: String,
        /// Cause of the local abort.
        reason: NackReason,
    },
    /// Accessibility tree snapshot answering `computer.inspect.started`.
    #[serde(rename = "computer.inspect.result")]
    ComputerInspectResult {
        /// Matching inspection request identifier.
        id: String,
        /// Frontmost application name or bundle/executable identifier.
        frontmost_app: String,
        /// Frontmost window bounds.
        window_bounds: RectPx,
        /// Currently focused UI element, if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        focused_element: Option<InteractiveNode>,
        /// Bounded list of interactive elements in the active window.
        interactive_nodes: Vec<InteractiveNode>,
    },
    /// User or Host approval response for a `confirm_required` safety check.
    #[serde(rename = "computer.safety.decision")]
    ComputerSafetyDecision {
        /// Matching safety check identifier.
        check_id: String,
        /// Whether the action is approved.
        approved: bool,
        /// Approval persistence scope.
        scope: ApprovalScope,
    },
    /// Paginated local history response (`memory.history.page`).
    #[serde(rename = "memory.history.page")]
    MemoryHistoryPage {
        /// Correlation identifier matching `memory.history.request`.
        request_id: String,
        /// Cursor that produced this page.
        cursor: u64,
        /// Cursor for the subsequent page, if more rows remain.
        #[serde(skip_serializing_if = "Option::is_none")]
        next_cursor: Option<u64>,
        /// Retrieved history entries.
        entries: Vec<MemoryHistoryEntry>,
    },
    /// Sequential non-interleaved chunk of an attachment (`<= 8 MiB` total).
    #[serde(rename = "memory.attachment.chunk")]
    MemoryAttachmentChunk {
        /// Correlation identifier matching `memory.attachment.request`.
        request_id: String,
        /// Attachment identifier.
        attachment_id: String,
        /// 0-based sequential chunk index.
        index: u16,
        /// Total number of chunks (`count >= 1`).
        count: u16,
        /// Base64-encoded chunk bytes (sized so full JSON stays well under 64 KiB).
        data_base64: String,
    },
    /// Clears all active screen annotations.
    #[serde(rename = "annotations.clear")]
    AnnotationsClear,
    /// Pauses active session execution.
    #[serde(rename = "session.pause")]
    SessionPause,
    /// Resumes a paused session.
    #[serde(rename = "session.resume")]
    SessionResume,
    /// Unconditionally stops the active session and releases held keys.
    #[serde(rename = "session.stop")]
    SessionStop,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_and_client_events_roundtrip_with_expected_type_tags() {
        let srv = ServerEvent::SessionCreated {
            session_id: "sess-1".to_owned(),
            server_mode: ServerMode::Sidecar,
            model: "gpt-6.1-terra".to_owned(),
            capabilities: SessionCapabilities::default(),
        };
        let json = serde_json::to_string(&srv).unwrap();
        assert!(json.contains("\"type\":\"session.created\""));
        assert_eq!(serde_json::from_str::<ServerEvent>(&json).unwrap(), srv);

        let cli = ClientEvent::InputTextAppend {
            client_event_id: "ev-1".to_owned(),
            submission_id: "sub-1".to_owned(),
            text: "Use the blue template instead".to_owned(),
            mode: ExecutionMode::Act,
            steer: true,
            partial: false,
            visual_control: false,
            target_os: Some("windows".to_owned()),
            desktop_state: None,
            max_steps: None,
        };
        let cli_json = serde_json::to_string(&cli).unwrap();
        assert!(cli_json.contains("\"type\":\"input.text.append\""));
        assert_eq!(serde_json::from_str::<ClientEvent>(&cli_json).unwrap(), cli);
    }
}
