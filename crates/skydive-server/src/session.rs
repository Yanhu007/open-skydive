//! Core `SessionActor` orchestrating capture observations, line-streamed DSL dispatch,
//! mid-flight steering preemption, `nack` -> `inspect` escalation, and `Guardian` approvals.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde::Serialize;
use skydive_copilot::progress::ActionEvidence;
use skydive_copilot::{
    ConversationPrefix, DEFAULT_COPILOT_MODEL, StreamedTurnItem, TemporalVisionBundle,
    VisualWarning,
};
use skydive_guardian::{ActionContext, GuardianEngine};
use skydive_proto::dsl::primary_modifier;
use skydive_proto::{
    AxDiffTracker, ClientEvent, CommandBody, CommandUpdate, CommandUpdateOp, DragFeedback,
    InspectScope, MAX_TRACK_AGE_MS, MOTION_HORIZON_MS, ModelCall, MouseButton, OutcomeSignal,
    Point, ReasoningEffort, RepeatTarget, SafetyOutcome, SafetyTier, ScreenFramePayload,
    ServerEvent, ServerMode, SessionCapabilities, TRACK_REST_MS, TrackedTarget, VisualBatch,
    VisualGesture, format_ax_diff, format_dsl_line,
};
use skydive_transport::{ServerTransport, TransportError};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::instant_router::InstantRouter;
use crate::turn_runner::TurnRunner;
use crate::verification::{self, Check, EditReference, Finding, Rejection};

/// Hard per-turn cap on mutating desktop actions to prevent blind speculative over-batching.
const MAX_MUTATING_ACTIONS_PER_TURN: usize = 6;
/// Maximum wheel notches per single `scroll` command (prevents coordinate-scale runaway scrolls).
const MAX_SCROLL_NOTCHES: i32 = 20;
/// Drain a normal response trailer for socket reuse, but never wait for a long
/// continuation based on a snapshot the model has just asked to replace.
const OBSERVATION_DRAIN_GRACE: Duration = Duration::from_millis(250);
/// Adaptive fallback when the executor has no shorter visual evidence limit.
const MOTION_DECISION_BUDGET: Duration = Duration::from_secs(12);
const WATCH_BUDGET: Duration = Duration::from_millis(2_500);
const WATCH_TIMEOUTS_PER_GOAL: u8 = 2;
const VERIFY_EDIT: &str = "Verify the result of the last edit or activation against the current screen. Do not repeat the action. Return done only for a verified result; otherwise inspect or continue with the missing step.";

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

/// Local comparison only. Never persist a fingerprint of typed input.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReplayKey(u64);

impl std::fmt::Debug for ReplayKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReplayKey(..)")
    }
}

/// Match the dispatched arguments, not the truncated history line. An
/// implicit pointer or a renumbered AX index cannot identify the same input.
pub fn replay_key(command: &CommandBody) -> Option<ReplayKey> {
    let mut hash = DefaultHasher::new();
    match command {
        CommandBody::Press { .. } | CommandBody::Hotkey { .. } => {
            ("key", command.key_chord()?).hash(&mut hash);
        }
        CommandBody::Click {
            button,
            point: Some(p),
        } => {
            (
                "click",
                std::mem::discriminant(button),
                p.x.to_bits(),
                p.y.to_bits(),
            )
                .hash(&mut hash);
        }
        CommandBody::Text { content } => ("text", content).hash(&mut hash),
        _ => return None,
    }
    Some(ReplayKey(hash.finish()))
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

/// Independently measurable changes to the baseline. Production only opts into
/// the combined profile explicitly; no profile disables existing safety checks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnProfile {
    #[default]
    Standard,
    CurrentFrame,
    MinimalEffort,
    SelectiveVerification,
    Adaptive,
}

/// Local actor boundaries for the first parsed mutation of a model attempt.
/// A withheld proposal has no entry, even if a later command is allowed.
#[derive(Debug, Clone, Copy)]
pub struct InputDispatch {
    pub batch_seq: u64,
    pub received: Instant,
    pub approved: Instant,
}

/// Local review of one logical request, after count and destination checks.
#[derive(Debug, Serialize)]
pub struct ReviewDecision {
    /// Zero-based across all actor and reviewer attempts, not network retries.
    pub request_index: usize,
    pub batch_seq: u64,
    pub call: ModelCall,
    pub verdict: OutcomeSignal,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<ReviewedTerminal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewedTerminal {
    HeldDone,
    HeldFail,
    AllowedDone,
    AllowedFail,
}

/// Counts model attempts, including retries that do not produce a client telemetry frame.
/// An interrupted attempt can have no reported usage, even if it was billable.
#[derive(Debug, Default, Serialize)]
pub struct SessionMetrics {
    /// Opt-in, same-process replay diagnostics. Never transmit monotonic instants.
    #[serde(skip)]
    pub input_dispatches: Option<Vec<InputDispatch>>,
    /// Opt-in categorical evidence only. An interrupted review has no decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviews: Option<Vec<ReviewDecision>>,
    pub requests: usize,
    pub retries: usize,
    pub motion_refreshes: usize,
    pub motion_refresh_timeouts: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_model: Option<String>,
    pub fast_watches: usize,
    /// Watches that requested a fresh primary decision without dispatching.
    pub fast_handoffs: usize,
    pub fast_timeouts: usize,
    pub fast_skipped: usize,
    pub fresh_retries: usize,
    /// Proposed completions withheld for an edit or gesture check, not transport retries.
    pub verification_challenges: usize,
    /// Deliberate checks continued on a new observation requested by the verifier.
    pub verification_followups: usize,
    pub coalesced_waits: usize,
    pub omitted_keyframes: usize,
    pub stationary_observations: usize,
    pub track_losses: usize,
    pub drag_measurements: usize,
    pub limited_drags: usize,
    pub alignment_rechecks: usize,
    pub manipulation_checks: usize,
    pub deferred_gestures: usize,
    pub images: usize,
    pub minimal: usize,
    pub deliberate: usize,
    pub completed: usize,
    pub usage_reports: usize,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
}

impl SessionMetrics {
    pub(crate) fn begin_request(
        &mut self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
    ) {
        self.requests += 1;
        self.images += tail.context_frames.len()
            + usize::from(!tail.curr_screen_webp.is_empty())
            + usize::from(tail.prev_keyframe_webp.is_some())
            + usize::from(tail.cursor_crop_2x_webp.is_some());
        match prefix.reasoning_effort() {
            ReasoningEffort::Minimal => self.minimal += 1,
            ReasoningEffort::Medium | ReasoningEffort::High => self.deliberate += 1,
            ReasoningEffort::Low => {}
        }
    }

    pub(crate) fn complete_request(&mut self, usage: &skydive_copilot::ResponseUsage) {
        self.completed += 1;
        self.usage_reports += usize::from(usage.input_tokens > 0);
        self.input_tokens += usage.input_tokens;
        self.cached_tokens += usage.cached_input_tokens;
        self.output_tokens += usage.output_tokens;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activity {
    Idle,
    Inspection,
    Input,
}

#[derive(Debug)]
struct SentAction {
    id: String,
    line: String,
    evidence: ActionEvidence,
    replay_key: Option<ReplayKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionState {
    Idle,
    StartTurn(Activity),
    Streaming,
    AwaitingResults,
    AwaitingInspect,
    Listening { resume_turn: bool },
    Paused { resume_turn: bool },
    Closed,
}

impl SessionState {
    fn has_outstanding_batch(self) -> bool {
        matches!(self, Self::Streaming | Self::AwaitingResults)
    }

    fn can_resume(self) -> bool {
        match self {
            Self::Paused { resume_turn } | Self::Listening { resume_turn } => resume_turn,
            Self::Idle | Self::Closed => false,
            Self::StartTurn(_)
            | Self::Streaming
            | Self::AwaitingResults
            | Self::AwaitingInspect => true,
        }
    }
}

/// Consumed at the start of one turn. Only a primary wait can arm a watch;
/// a handoff is a normal primary decision, not a retry of a challenged answer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum NextObservation {
    #[default]
    Primary,
    AfterWait,
    Following,
    AfterGesture(VisualGesture),
    Handoff,
    MotionRefresh,
    Retry,
}

/// A verification request may need one more observation. Acknowledging that
/// read does not verify the edit; the primary must still decide on new pixels.
#[derive(Debug, Default, PartialEq, Eq)]
enum Verification {
    #[default]
    Clear,
    Pending,
    Checking,
    Reading(String),
    FollowUp,
}

impl Verification {
    fn interrupt(&mut self) {
        if *self != Self::Clear {
            *self = Self::Pending;
        }
    }

    fn dispatched(&mut self, command: &CommandBody, id: &str) {
        match command {
            CommandBody::Click { .. }
            | CommandBody::ClickElement { .. }
            | CommandBody::Text { .. }
            | CommandBody::TextElement { .. }
            | CommandBody::Press { .. }
            | CommandBody::KeyOnCue { .. }
            | CommandBody::Hold { .. }
            | CommandBody::Hotkey { .. }
            | CommandBody::Drag { .. } => *self = Self::Pending,
            CommandBody::VerifyUia { .. } => *self = Self::Clear,
            CommandBody::Sleep { ms: 1.. } | CommandBody::Inspect if *self == Self::Checking => {
                *self = Self::Reading(id.to_owned());
            }
            // A mixed batch is not a verification-only read.
            _ => self.interrupt(),
        }
    }
}

#[derive(Debug, Default)]
struct VisualControl {
    enabled: bool,
    batch: VisualBatch,
    pending: Option<TrackedTarget>,
    drag: Option<DragFeedback>,
    previous_drag: Option<DragFeedback>,
    next: NextObservation,
}

impl VisualControl {
    fn take_for(
        &mut self,
        frame: Option<&ScreenFramePayload>,
    ) -> (bool, Option<TrackedTarget>, Option<DragFeedback>) {
        let pending = self.pending.take();
        let drag = self.drag.take();
        let Some(frame) = frame.filter(|f| {
            self.enabled
                && !f.webp_bytes.is_empty()
                && f.frame_generation != 0
                && f.capture_ntp_ms != 0
        }) else {
            return (false, None, None);
        };
        let valid = |p: Point| (0.0..=1000.0).contains(&p.x) && (0.0..=1000.0).contains(&p.y);
        let matches_frame = |at, generation, display| {
            at == frame.capture_ntp_ms
                && generation == frame.frame_generation
                && display == frame.display_id
        };
        let target = pending.filter(|t| {
            matches_frame(t.capture_ntp_ms, t.frame_generation, t.display_id)
                && valid(t.point)
                && t.velocity.x.is_finite()
                && t.velocity.y.is_finite()
                && t.stationary_ms
                    .is_none_or(|ms| (TRACK_REST_MS..=MAX_TRACK_AGE_MS).contains(&u64::from(ms)))
        });
        let drag = drag.filter(|d| {
            matches_frame(d.capture_ntp_ms, d.frame_generation, d.display_id)
                && valid(d.from)
                && valid(d.to)
                && valid(d.observed)
                && d.destination.is_none_or(valid)
        });
        (true, target, drag)
    }
}

/// Two independently matched endpoints and nearby successive grabs are
/// necessary: a static drawing surface is not a handle failing to move.
fn drag_shortfall(previous: DragFeedback, current: DragFeedback) -> Option<VisualWarning> {
    let (a, b) = (previous.destination?, current.destination?);
    let near = |p: Point, q: Point| (p.x - q.x).hypot(p.y - q.y) <= 16.0;
    let advanced = |d: DragFeedback| {
        (d.observed.x - d.from.x) * (d.to.x - d.from.x)
            + (d.observed.y - d.from.y) * (d.to.y - d.from.y)
            > 0.0
    };
    if previous.display_id != current.display_id
        || previous.frame_generation != current.frame_generation
        || !(advanced(previous) || advanced(current))
        || !(1..=MAX_TRACK_AGE_MS).contains(
            &current
                .capture_ntp_ms
                .saturating_sub(previous.capture_ntp_ms),
        )
        || !near(previous.observed, current.from)
        || !near(a, current.to)
        || !near(a, b)
    {
        return None;
    }
    let limited = |axis: fn(Point) -> f32| {
        let direction = axis(previous.to) - axis(previous.from);
        [(previous, a), (current, b)]
            .into_iter()
            .all(|(d, destination)| {
                let request = axis(d.to) - axis(d.from);
                let gap = axis(destination) - axis(d.observed);
                // Require a material gap in the original direction, not overshoot.
                request.abs() >= 16.0
                    && request * direction > 0.0
                    && gap * request.signum() >= 0.75 * request.abs()
            })
    };
    match (limited(|p| p.x), limited(|p| p.y)) {
        (true, true) => Some(VisualWarning::LimitedBoth),
        (true, false) => Some(VisualWarning::LimitedHorizontal),
        (false, true) => Some(VisualWarning::LimitedVertical),
        (false, false) => None,
    }
}

/// Stateful per-session orchestrator actor.
#[derive(Debug)]
pub struct SessionActor {
    config: SessionConfig,
    transport: ServerTransport,
    runner: Arc<dyn TurnRunner>,
    guardian: GuardianEngine,
    interactive_approvals: bool,
    confirm_repeats: bool,
    held_telemetry: Option<ServerEvent>,
    profile: TurnProfile,
    verification: Verification,
    instant_router: InstantRouter,
    prefix: Option<ConversationPrefix>,
    prev_keyframe: Option<ScreenFramePayload>,
    visual: VisualControl,
    watch_timeouts: u8,
    origin_reference: EditReference,
    idle_rejection: Option<Rejection>,
    last_sent_input: Option<ReplayKey>,
    uncertain_inputs: HashSet<ReplayKey>,
    selection: SelectionGuard,
    latest_action_ctx: ActionContext,
    ax_diff_tracker: AxDiffTracker,
    pending_inspect_summary: Option<String>,
    batch_activity: Activity,
    last_turn_dsl: Vec<SentAction>,
    unresolved_batch: Option<u64>,
    last_turn_truncated_count: usize,
    total_mutating_actions_emitted: usize,
    last_turn_nav_only_count: u8,
    fail_challenge_count: u8,
    nav_done_challenge_count: u8,
    zero_action_done_challenge_count: u8,
    batch_seq: u64,
    command_seq: u64,
    inspect_seq: u64,
    pending_inspects: HashSet<String>,
    submission_seq: u64,
    state: SessionState,
    goal_completed: bool,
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
            interactive_approvals: false,
            confirm_repeats: false,
            held_telemetry: None,
            profile: if std::env::var("SKYDIVE_ADAPTIVE_LOOP").is_ok_and(|v| v == "1") {
                TurnProfile::Adaptive
            } else {
                TurnProfile::Standard
            },
            verification: Verification::Clear,
            instant_router: InstantRouter::for_current_os(),
            prefix: None,
            prev_keyframe: None,
            visual: VisualControl::default(),
            watch_timeouts: 0,
            origin_reference: EditReference::default(),
            idle_rejection: None,
            last_sent_input: None,
            uncertain_inputs: HashSet::new(),
            selection: SelectionGuard::default(),
            latest_action_ctx: ActionContext::default(),
            ax_diff_tracker: AxDiffTracker::new(),
            pending_inspect_summary: None,
            batch_activity: Activity::Idle,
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
            inspect_seq: 0,
            pending_inspects: HashSet::new(),
            submission_seq: 0,
            state: SessionState::Idle,
            goal_completed: false,
            consecutive_inspect_turns: 0,
        }
    }

    #[must_use]
    pub const fn with_turn_profile(mut self, profile: TurnProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Keep a live HUD task open for a decision instead of completing the batch early.
    #[must_use]
    pub const fn with_interactive_approvals(mut self) -> Self {
        self.interactive_approvals = true;
        self
    }

    /// A trusted host can also require one-shot consent before an identical
    /// input on a later batch, even before any disputed completion.
    #[must_use]
    pub const fn with_repeat_confirmation(mut self) -> Self {
        self.confirm_repeats = true;
        self
    }

    /// Runs the session event loop until the client sends `session.stop` or disconnects.
    pub async fn run(self) -> Result<(), TransportError> {
        self.run_with_metrics(&mut SessionMetrics::default()).await
    }

    pub async fn run_with_metrics(
        mut self,
        metrics: &mut SessionMetrics,
    ) -> Result<(), TransportError> {
        self.transport
            .send_event(ServerEvent::SessionCreated {
                session_id: self.config.session_id.clone(),
                server_mode: self.config.server_mode,
                model: self.config.model.clone(),
                capabilities: self.config.capabilities.clone(),
            })
            .await?;

        while self.state != SessionState::Closed {
            if let SessionState::StartTurn(activity) = self.state {
                self.execute_streaming_turn(metrics, activity).await?;
            } else {
                let event = self.transport.recv_event().await;
                self.handle_event(event).await?;
            }
        }
        Ok(())
    }

    fn clear_pending_batch(&mut self) {
        self.guardian.cancel_pending();
        self.verification.interrupt();
        self.visual = VisualControl {
            enabled: self.visual.enabled,
            ..VisualControl::default()
        };
        self.held_telemetry = None;
        self.pending_inspects.clear();
        self.batch_activity = Activity::Idle;
        self.last_turn_dsl.clear();
        self.last_turn_truncated_count = 0;
    }

    async fn cancel_batch(&mut self, timestamp_ms: u64) -> Result<(), TransportError> {
        // A pause can retire a terminal after input was posted but before
        // its receipt. Neither completion nor permission to retry survives.
        self.goal_completed = false;
        if self.batch_activity == Activity::Input {
            self.unresolved_batch = Some(self.batch_seq);
            self.uncertain_inputs.extend(
                self.last_turn_dsl
                    .iter()
                    .filter_map(|action| action.replay_key),
            );
        }
        self.clear_pending_batch();
        self.pending_inspect_summary = None;
        if self.state.has_outstanding_batch()
            || (timestamp_ms > 0 && self.batch_seq > 0 && self.state.can_resume())
        {
            self.transport
                .send_event(ServerEvent::ComputerCommands {
                    batch_seq: self.batch_seq,
                    updates: vec![CommandUpdate {
                        op: CommandUpdateOp::Cancelled,
                        id: format!("batch-{}", self.batch_seq),
                        input_video_capture_ntp_ms: timestamp_ms,
                        frame_generation: 0,
                        command: None,
                    }],
                })
                .await?;
        }
        Ok(())
    }

    async fn hold_for_speech(&mut self, timestamp_ms: u64) -> Result<(), TransportError> {
        if !matches!(self.state, SessionState::Paused { .. })
            && (timestamp_ms > 0 || !matches!(self.state, SessionState::Listening { .. }))
        {
            let resume_turn = self.state.can_resume();
            self.cancel_batch(timestamp_ms).await?;
            self.origin_reference = EditReference::default();
            self.idle_rejection = None;
            self.selection.context_menu = false;
            self.state = SessionState::Listening { resume_turn };
        }
        Ok(())
    }

    async fn request_observation(&mut self) -> Result<(), TransportError> {
        self.state = SessionState::AwaitingInspect;
        self.inspect_seq += 1;
        let id = format!("insp-{}", self.inspect_seq);
        self.pending_inspects.insert(id.clone());
        self.transport
            .send_event(ServerEvent::ComputerInspectStarted {
                id,
                scope: InspectScope::FrontmostWindow,
            })
            .await
    }

    async fn handoff_watch(&mut self, metrics: &mut SessionMetrics) -> Result<(), TransportError> {
        metrics.fast_handoffs += 1;
        self.visual.next = NextObservation::Handoff;
        self.request_observation().await
    }

    async fn reject_observation(
        &mut self,
        reason: &str,
        message: &str,
    ) -> Result<(), TransportError> {
        self.transport
            .send_event(ServerEvent::Error {
                code: "stale_observation".into(),
                reason: reason.into(),
                message: message.into(),
            })
            .await?;
        self.clear_pending_batch();
        self.pending_inspect_summary = None;
        self.state = SessionState::Idle;
        Ok(())
    }

    async fn refresh_motion(
        &mut self,
        metrics: &mut SessionMetrics,
        next: NextObservation,
    ) -> Result<(), TransportError> {
        if next == NextObservation::MotionRefresh {
            metrics.motion_refresh_timeouts += 1;
            return self
                .reject_observation(
                    "motion_refresh_exhausted",
                    "The replacement visual decision also expired before input. Task stopped.",
                )
                .await;
        }
        metrics.motion_refreshes += 1;
        tracing::warn!(
            batch_seq = self.batch_seq,
            "refreshing motion before a late first command"
        );
        if self.visual.enabled {
            self.visual.next = NextObservation::MotionRefresh;
        }
        self.request_observation().await
    }

    #[allow(clippy::too_many_lines)]
    async fn handle_event(&mut self, event: Option<ClientEvent>) -> Result<(), TransportError> {
        if let Some(event) = event {
            match event {
                ClientEvent::InputTextAppend {
                    client_event_id,
                    submission_id,
                    text,
                    desktop_state,
                    mode,
                    steer,
                    partial,
                    visual_control,
                    target_os,
                    max_steps,
                } => {
                    self.submission_seq += 1;
                    if self.state.has_outstanding_batch() {
                        self.transport.retire_through(self.batch_seq);
                    }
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

                    if partial {
                        self.hold_for_speech(0).await?;
                        return Ok(());
                    }
                    self.cancel_batch(0).await?;
                    let refresh = self.prev_keyframe.take().is_some() && steer;
                    self.origin_reference = EditReference::default();
                    self.idle_rejection = None;
                    self.last_sent_input = None;
                    self.uncertain_inputs.clear();
                    self.verification = Verification::Clear;
                    self.total_mutating_actions_emitted = 0;
                    self.last_turn_nav_only_count = 0;
                    self.fail_challenge_count = 0;
                    self.nav_done_challenge_count = 0;
                    self.zero_action_done_challenge_count = 0;
                    self.consecutive_inspect_turns = 0;
                    if steer && let Some(prefix) = &mut self.prefix {
                        prefix.append_steer(&text);
                    } else {
                        self.unresolved_batch = None;
                        self.watch_timeouts = 0;
                        self.visual.enabled =
                            visual_control && mode == skydive_proto::ExecutionMode::Act;
                        let mut goal = text.clone();
                        if let Some(state) = desktop_state {
                            goal.push_str("\n[Desktop state: ");
                            goal.push_str(&state);
                            goal.push(']');
                        }
                        let mut prefix = ConversationPrefix::new_for_os(
                            self.config.model.clone(),
                            &goal,
                            mode,
                            target_os.as_deref(),
                        );
                        let policy = self.config.policy;
                        prefix.set_efforts(policy.actor_effort, policy.review_effort);
                        prefix.progress.set_budget(max_steps);
                        prefix.progress.set_check_window(policy.check_window);
                        self.prefix = Some(prefix);
                    }

                    if matches!(self.state, SessionState::Paused { .. }) {
                        self.state = SessionState::Paused { resume_turn: true };
                    } else if refresh {
                        // An interrupted batch may already have changed the target.
                        self.request_observation().await?;
                    } else if self.config.enable_instant_router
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
                        self.state = SessionState::StartTurn(Activity::Idle);
                    }
                }
                ClientEvent::VoiceBargeIn {
                    speech_start_ntp_ms,
                } => {
                    self.hold_for_speech(speech_start_ntp_ms).await?;
                }
                ClientEvent::ComputerCommandResults {
                    batch_seq,
                    settled_in_ms,
                    results,
                } => {
                    // Older clients have no command ID to advance on a held, empty turn.
                    let empty = self.last_turn_dsl.is_empty()
                        && results.is_empty()
                        && batch_seq < self.batch_seq;
                    if self.state != SessionState::AwaitingResults
                        || self.guardian.pending_count() != 0
                        || (batch_seq != self.batch_seq && !empty)
                    {
                        tracing::debug!(batch_seq, "ignoring results outside the active batch");
                        return Ok(());
                    }
                    let mut activity = Activity::Idle;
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
                        let receipt = |id: &str| {
                            let mut matches = results.iter().filter(|r| r.command_id == id);
                            let first = matches.next()?;
                            matches.next().is_none().then_some(first)
                        };
                        let missing = actions.iter().filter(|a| receipt(&a.id).is_none()).count();
                        let has_failure = failed_count > 0 || !errors.is_empty() || missing > 0;
                        // A read can validate the result, but cannot tell us
                        // whether an earlier failed native call delivered input.
                        if self.batch_activity == Activity::Input {
                            self.uncertain_inputs.clear();
                            if has_failure {
                                self.last_sent_input = None;
                            }
                        }
                        if !has_failure {
                            if self.pending_inspects.is_empty() {
                                activity = self.batch_activity;
                            }
                            if let [.., prior, last] = actions.as_mut_slice()
                                && last.evidence.is_enter()
                            {
                                prior.evidence.mark_submitted();
                            }
                            prefix
                                .progress
                                .observe_navigation_run(actions.iter().map(|a| a.line.as_str()));
                            for sequence in actions.windows(3) {
                                let [chord, text, submit] = sequence else {
                                    continue;
                                };
                                if matches!(
                                    chord.line.to_ascii_lowercase().as_str(),
                                    "hotkey ctrl+l" | "hotkey cmd+l" | "hotkey command+l"
                                ) && matches!(
                                    submit.line.to_ascii_lowercase().as_str(),
                                    "press enter" | "press return"
                                ) {
                                    prefix.progress.address_submission(text.evidence);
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
                                .map(|action| {
                                    let dsl = action.line;
                                    match receipt(&action.id) {
                                        Some(r) if r.ok && r.error.is_none() => {
                                            prefix.progress.acknowledge(action.evidence);
                                            if is_save_shortcut(&dsl) {
                                                prefix.note_save_attempt();
                                            }
                                            dsl
                                        }
                                        Some(r) => {
                                            aborted = true;
                                            self.uncertain_inputs.extend(action.replay_key);
                                            match &r.error {
                                                Some(err) => format!("{dsl} [FAILED: {err}]"),
                                                None => format!("{dsl} [FAILED]"),
                                            }
                                        }
                                        None if aborted => format!("{dsl} [SKIPPED]"),
                                        None => {
                                            self.uncertain_inputs.extend(action.replay_key);
                                            format!("{dsl} [UNKNOWN]")
                                        }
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
                        if activity == Activity::Input {
                            prefix.append_input_step(batch_seq, app, &summary, settled_in_ms);
                        } else {
                            prefix.append_completed_step(app, &summary, settled_in_ms);
                        }
                        prefix.compact_if_due(16);
                        if has_failure {
                            self.goal_completed = false;
                            prefix.progress.require_readback();
                            prefix.escalate_effort();
                        } else {
                            prefix.reset_effort();
                        }
                    }
                    let next = self.visual.next;
                    let VisualBatch { gesture, last_drag } = self.visual.batch;
                    let previous_drag = self.visual.previous_drag;
                    let read_completed = self.pending_inspects.is_empty()
                        && matches!((&self.verification, results.as_slice()),
                            (Verification::Reading(id), [result])
                                if result.command_id == *id && result.ok && result.error.is_none());
                    self.clear_pending_batch();
                    if read_completed {
                        self.verification = Verification::FollowUp;
                    }
                    if self.visual.enabled
                        && results.iter().all(|r| r.ok)
                        && let Some(last) = results.last()
                    {
                        if next == NextObservation::Following {
                            self.visual.pending = last.tracked_target;
                        }
                        self.visual.drag = last
                            .drag_feedback
                            .filter(|d| last_drag == Some((d.from, d.to)));
                        if self.visual.drag.is_some() {
                            self.visual.previous_drag = previous_drag;
                        }
                        self.visual.next = if gesture == VisualGesture::Idle {
                            next
                        } else {
                            NextObservation::AfterGesture(gesture)
                        };
                    } else if next == NextObservation::Following {
                        self.visual.next = next;
                    } else if gesture != VisualGesture::Idle {
                        // A partially failed gesture may still have changed the screen.
                        self.visual.next = NextObservation::Handoff;
                    }
                    self.state = if self.goal_completed {
                        SessionState::Idle
                    } else {
                        SessionState::StartTurn(activity)
                    };
                }
                ClientEvent::ComputerInputNack {
                    batch_seq,
                    aborted_from_command_id,
                    reason,
                } => {
                    if batch_seq != self.batch_seq || !self.state.has_outstanding_batch() {
                        tracing::debug!(batch_seq, "ignoring nack outside the active batch");
                        return Ok(());
                    }
                    // A nack aborts the remainder of the streamed batch (including any trailing `done`),
                    // so the goal is not completed and must continue on the recovery turn.
                    self.goal_completed = false;
                    if let Some(prefix) = &mut self.prefix {
                        prefix.progress.require_readback();
                        prefix.append_nack(&format!("{reason:?}"), &aborted_from_command_id);
                    }
                    let interrupted_gesture = self.visual.batch.gesture != VisualGesture::Idle;
                    let following = self.visual.next == NextObservation::Following;
                    self.clear_pending_batch();
                    if following {
                        self.visual.next = NextObservation::Following;
                    } else if interrupted_gesture {
                        self.visual.next = NextObservation::Handoff;
                        self.pending_inspect_summary = Some(
                            "Part or all of the gesture was rejected. Check which steps already took effect on the new screen. Do not replay the whole batch.".into(),
                        );
                    }
                    self.request_observation().await?;
                }
                ClientEvent::ComputerInspectResult {
                    id,
                    frontmost_app,
                    window_bounds,
                    focused_element,
                    interactive_nodes,
                } => {
                    if !self.pending_inspects.remove(&id) {
                        tracing::debug!("ignoring an obsolete inspect response");
                        return Ok(());
                    }
                    self.latest_action_ctx.target_app = Some(frontmost_app.clone());
                    self.latest_action_ctx.focused_element = focused_element;
                    let diff = self.ax_diff_tracker.update(
                        &frontmost_app,
                        window_bounds,
                        &interactive_nodes,
                    );
                    let mut context = format_ax_diff(&diff, self.consecutive_inspect_turns);
                    if matches!(
                        self.visual.next,
                        NextObservation::Retry | NextObservation::Handoff
                    ) && let Some(guard) = self.pending_inspect_summary.take()
                    {
                        context.push('\n');
                        context.push_str(&guard);
                    }
                    self.pending_inspect_summary = Some(context);
                    if self.state == SessionState::AwaitingInspect {
                        self.state = SessionState::StartTurn(Activity::Idle);
                    }
                }
                ClientEvent::ComputerSafetyDecision {
                    check_id,
                    approved,
                    scope,
                } => {
                    if let Some(pending) = self.guardian.resolve(&check_id, approved, scope) {
                        if approved {
                            let source = self.prev_keyframe.as_ref();
                            self.emit_ready_command(
                                pending.command,
                                source.map_or(0, |frame| frame.capture_ntp_ms),
                                source.map_or(0, |frame| frame.frame_generation),
                            )
                            .await?;
                            if let Some(event) = self.held_telemetry.take() {
                                self.transport.send_event(event).await?;
                            }
                        } else if self.interactive_approvals {
                            self.stop_session("approval_declined", "Action declined by user.")
                                .await?;
                        }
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
                    if !matches!(self.state, SessionState::Paused { .. }) {
                        let resume_turn = self.state.can_resume();
                        self.cancel_batch(0).await?;
                        self.state = SessionState::Paused { resume_turn };
                    }
                }
                ClientEvent::SessionResume => {
                    if let SessionState::Paused { resume_turn }
                    | SessionState::Listening { resume_turn } = self.state
                    {
                        if resume_turn {
                            self.request_observation().await?;
                        } else {
                            self.state = SessionState::Idle;
                        }
                    }
                }
                ClientEvent::SessionStop => {
                    self.stop_session("client_stop", "Session stopped by client.")
                        .await?;
                }
            }
        } else {
            self.state = SessionState::Closed;
        }
        Ok(())
    }

    async fn stop_session(&mut self, reason: &str, message: &str) -> Result<(), TransportError> {
        self.guardian.revoke_all();
        self.state = SessionState::Closed;
        self.transport
            .send_event(ServerEvent::SessionClosed {
                code: "stopped".to_owned(),
                reason: reason.to_owned(),
                message: message.to_owned(),
            })
            .await
    }

    async fn finish_batch(&mut self, telemetry: ServerEvent) -> Result<(), TransportError> {
        if self.interactive_approvals && self.guardian.pending_count() > 0 {
            self.held_telemetry = Some(telemetry);
            return Ok(());
        }
        self.transport.send_event(telemetry).await
    }

    async fn execute_instant_batch(
        &mut self,
        commands: Vec<CommandBody>,
    ) -> Result<(), TransportError> {
        let frame = self.transport.try_take_screen_frame();
        let capture_ntp_ms = frame.as_ref().map_or(0, |f| f.capture_ntp_ms);
        let frame_generation = frame.as_ref().map_or(0, |f| f.frame_generation);
        self.prev_keyframe = frame;
        self.batch_seq += 1;
        self.state = SessionState::AwaitingResults;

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
                            repeat_target: None,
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
                            repeat_target: None,
                        })
                        .await?;
                    break;
                }
                SafetyOutcome::Cancelled => break,
            }
        }

        self.finish_batch(ServerEvent::TelemetryFrame {
            frame_id: self.batch_seq,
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

    /// Read-only reviews share the actor's cancellation boundary. Never apply a
    /// verdict to a new goal or wait for a reviewer to finish before stopping.
    async fn review(
        &mut self,
        check: Check,
        claim: Option<&CommandBody>,
        current: &Bytes,
        calls: &mut Vec<ModelCall>,
        metrics: &mut SessionMetrics,
    ) -> Result<Option<Finding>, TransportError> {
        let runner = self.runner.clone();
        let request = verification::prepare(
            self.prefix
                .as_ref()
                .expect("review requires an active goal"),
            check,
            &self.origin_reference,
            current.clone(),
            calls,
        );
        let request_index = metrics.requests;
        let verdict = {
            let pending = verification::review(runner.as_ref(), request, metrics);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    event = self.transport.recv_event() => {
                        self.handle_event(event).await?;
                        if self.state != SessionState::Streaming {
                            return Ok(None);
                        }
                    }
                    verdict = &mut pending => break verdict,
                }
            }
        };
        let finding = verification::apply(
            self.prefix.as_mut().expect("reviewed goal is still active"),
            &mut self.origin_reference,
            check,
            verdict,
        );
        if let Some(reviews) = &mut metrics.reviews {
            let verdict = finding.signal();
            let terminal = claim.map(|cmd| {
                match (
                    matches!(cmd, CommandBody::Done { .. }),
                    verification::agrees(cmd, verdict),
                ) {
                    (true, true) => ReviewedTerminal::AllowedDone,
                    (true, false) => ReviewedTerminal::HeldDone,
                    (false, true) => ReviewedTerminal::AllowedFail,
                    (false, false) => ReviewedTerminal::HeldFail,
                }
            });
            reviews.push(ReviewDecision {
                request_index,
                batch_seq: self.batch_seq,
                call: *calls
                    .last()
                    .expect("review records its role before starting"),
                verdict,
                terminal,
            });
        }
        Ok(Some(finding))
    }

    #[allow(clippy::too_many_lines)]
    async fn execute_streaming_turn(
        &mut self,
        metrics: &mut SessionMetrics,
        activity: Activity,
    ) -> Result<(), TransportError> {
        let observation = self.transport.try_take_observation();
        let frame = observation.as_ref().map(|obs| &obs.current);
        let capture_ntp_ms = frame.as_ref().map_or(0, |f| f.capture_ntp_ms);
        let frame_generation = frame.as_ref().map_or(0, |f| f.frame_generation);
        let curr_webp = frame
            .as_ref()
            .map_or_else(Bytes::new, |f| f.webp_bytes.clone());
        let (visual_control, tracked_target, drag_feedback) = self.visual.take_for(frame);
        let next = std::mem::take(&mut self.visual.next);
        let newer = self
            .prev_keyframe
            .as_ref()
            .zip(frame)
            .is_some_and(|(old, current)| {
                old.frame_generation == current.frame_generation
                    && old.display_id == current.display_id
                    && (old.width, old.height) == (current.width, current.height)
                    && old.capture_ntp_ms < current.capture_ntp_ms
            });
        let fresh = visual_control && newer;
        if next != NextObservation::Primary && !fresh {
            return self
                .reject_observation(
                    "retry_requires_new_pixels",
                    "No newer authorized screen for visual verification or recovery.",
                )
                .await;
        }
        let drag_feedback = drag_feedback.filter(|_| fresh);
        metrics.drag_measurements += usize::from(drag_feedback.is_some());
        let gesture = match next {
            NextObservation::AfterGesture(gesture) => gesture,
            _ => VisualGesture::Idle,
        };
        let checkpoint = gesture != VisualGesture::Idle;
        metrics.manipulation_checks += usize::from(checkpoint);
        let lost = next == NextObservation::Following && tracked_target.is_none();
        metrics.track_losses += usize::from(lost);
        metrics.stationary_observations +=
            usize::from(tracked_target.is_some_and(|t| t.stationary_ms.is_some()));
        let previous_drag = self.visual.previous_drag.take();
        self.visual.previous_drag = drag_feedback.filter(|_| gesture == VisualGesture::Dragged);
        let shortfall = previous_drag
            .zip(self.visual.previous_drag)
            .and_then(|(previous, current)| drag_shortfall(previous, current));
        metrics.limited_drags += usize::from(shortfall.is_some());
        let crop_webp = self
            .transport
            .try_take_cursor_crop()
            .filter(|c| frame.is_some() && c.capture_ntp_ms == capture_ntp_ms)
            .map(|c| c.webp_bytes);
        let first_preview = observation
            .as_ref()
            .and_then(|o| o.context.first())
            .map_or(capture_ntp_ms, |sample| sample.frame.capture_ntp_ms);
        let previous = self
            .prev_keyframe
            .as_ref()
            .zip(frame)
            .filter(|(old, current)| {
                old.frame_generation == current.frame_generation
                    && old.display_id == current.display_id
                    && old.capture_ntp_ms < first_preview
                    && old.webp_bytes != current.webp_bytes
            })
            .map(|(old, _)| (old.capture_ntp_ms, old.webp_bytes.clone()));
        let prev_webp = self
            .prev_keyframe
            .as_ref()
            .map(|frame| frame.webp_bytes.clone());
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
        let awaiting_destination = self
            .prefix
            .as_ref()
            .is_some_and(|p| p.progress.awaiting_destination_view());
        let needs_distinct_view = awaiting_destination
            || self.idle_rejection.as_ref().is_some_and(|r| {
                r.finding == Finding::CountUnconfirmed || activity != Activity::Input
            });
        let response = self
            .idle_rejection
            .as_mut()
            .and_then(|r| r.response.take())
            .filter(|_| activity == Activity::Inspection && newer && !awaiting_destination);
        // A reordered frame must neither release a read-back nor replace its comparison view.
        let review_fresh = !curr_webp.is_empty()
            && (!needs_review
                || (self.idle_rejection.is_none() && !awaiting_destination)
                || self
                    .prev_keyframe
                    .as_ref()
                    .is_none_or(|f| f.capture_ntp_ms == 0 || capture_ntp_ms > f.capture_ntp_ms));
        let can_review = needs_review && review_fresh && self.selection.from_ms.is_none();
        let changed = match &prev_webp {
            Some(previous)
                if review_fresh
                    && previous != &curr_webp
                    && needs_review
                    && needs_distinct_view =>
            {
                let change = verification::view_change(previous.clone(), curr_webp.clone()).await;
                Some(change.is_some_and(|delta| {
                    delta.distinct || response.as_ref().is_some_and(|area| delta.overlaps(area))
                }))
            }
            Some(previous) if review_fresh => Some(previous != &curr_webp),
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
        if review_fresh && let Some(current) = frame {
            self.prev_keyframe = Some(current.clone());
        }
        let context_frames = observation.map(|obs| obs.context).unwrap_or_default();
        let speech_anchor = context_frames.iter().any(|frame| frame.speech_onset);
        let resume_check = self.verification == Verification::FollowUp
            && next == NextObservation::Primary
            && newer
            && frame_generation != 0
            && !curr_webp.is_empty()
            && !speech_anchor;
        if self.verification == Verification::FollowUp {
            self.verification = Verification::Pending;
        }
        if resume_check {
            let context = self.pending_inspect_summary.get_or_insert_with(String::new);
            if !context.is_empty() {
                context.push('\n');
            }
            context.push_str(VERIFY_EDIT);
        }

        self.batch_seq += 1;
        self.state = SessionState::Streaming;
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
        let mut response_before = None;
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
        }
        if let Some(rejection) = &self.idle_rejection {
            let context = self.pending_inspect_summary.get_or_insert_with(String::new);
            if !context.is_empty() {
                context.push('\n');
            }
            context
                .push_str("No new result evidence since the last check. Do not replay the edit. ");
            context.push_str(rejection.finding.correction());
        } else if can_review
            && self.unresolved_batch.is_none()
            && self.pending_inspect_summary.is_none()
            && let Some(prefix) = self.prefix.as_mut()
            && prefix.progress.take_delivery_check()
        {
            // An inventory can redirect work, never approve a terminal command.
            let Some(finding) = self
                .review(Check::Delivery, None, &curr_webp, &mut calls, metrics)
                .await?
            else {
                return Ok(());
            };
            if matches!(
                finding.signal(),
                OutcomeSignal::WrongTarget | OutcomeSignal::Incomplete
            ) || finding == Finding::CountUnconfirmed
            {
                signals.push(finding.signal());
                self.pending_inspect_summary = Some(finding.correction().to_owned());
                verdict = Some(finding);
                self.idle_rejection = Some(Rejection {
                    finding,
                    disputed_input: None,
                    response: None,
                });
            } else if finding.signal() == OutcomeSignal::ReviewUnavailable {
                signals.push(OutcomeSignal::ReviewUnavailable);
            }
        }

        for attempt in usize::from(next == NextObservation::Retry)..2 {
            let primary = self
                .prefix
                .as_ref()
                .expect("turn requires a submitted goal");
            let replanning = redirect.is_some()
                || verdict.is_some()
                || self.idle_rejection.is_some()
                || signals.contains(&OutcomeSignal::TerminalHeld)
                || signals.contains(&OutcomeSignal::InputHeld);
            let mut pending_claim = None;
            let mut held_input = None;
            let mut first_contact = None;
            let repair = self
                .origin_reference
                .for_repair()
                .filter(|_| !curr_webp.is_empty());
            let routine = attempt == 0
                && !replanning
                && repair.is_none()
                && !checkpoint
                && !lost
                && primary.reasoning_effort() == ReasoningEffort::Low
                && self.pending_inspect_summary.is_none()
                && crop_webp.is_none();
            let static_turn = routine && context_frames.is_empty() && tracked_target.is_none();
            let verification_pending = self.verification != Verification::Clear
                && (checkpoint
                    || matches!(
                        self.profile,
                        TurnProfile::SelectiveVerification | TurnProfile::Adaptive
                    ));
            let routine_visual = visual_control
                && routine
                && !speech_anchor
                && !verification_pending
                && drag_feedback.is_none();
            let passive_visual = routine_visual && tracked_target.is_none();
            let observer = self.runner.fast_watch_model().filter(|model| {
                passive_visual
                    && primary.model() == DEFAULT_COPILOT_MODEL
                    && *model != primary.model()
            });
            let after_wait = next == NextObservation::AfterWait
                && fresh
                && (!context_frames.is_empty() || previous.is_some());
            let budget_left = self.watch_timeouts < WATCH_TIMEOUTS_PER_GOAL;
            metrics.fast_skipped += usize::from(observer.is_some() && after_wait && !budget_left);
            let watch_model = observer.filter(|_| after_wait && budget_left);
            let fast_watch = watch_model.is_some();
            let mut prefix = if replanning {
                primary.replan_view()
            } else {
                watch_model.map_or_else(|| primary.clone(), |model| primary.for_fast_watch(model))
            };
            if retrying_rejection {
                prefix.escalate_effort();
            }
            if resume_check && attempt == 0 {
                prefix.escalate_effort();
                metrics.verification_followups += 1;
            }
            let routine_motion =
                routine && !curr_webp.is_empty() && !context_frames.is_empty() && !speech_anchor;
            // A replacement normally has an inspect result and no motion previews.
            // It still needs its own deadline, not a third attempt on expiry.
            let visual_motion = (routine_visual && !context_frames.is_empty())
                || (next == NextObservation::MotionRefresh
                    && !speech_anchor
                    && !verification_pending);
            let refresh_stalled_motion =
                visual_motion || (self.profile == TurnProfile::Adaptive && routine_motion);
            let motion_budget = if visual_motion {
                // Sidecar timestamps share a clock. A remote capture clock may be
                // skewed; bound server time and leave the final age check local.
                let elapsed = if self.config.server_mode == ServerMode::Sidecar {
                    u64::from(queue_ms)
                } else {
                    0
                };
                Duration::from_millis(MAX_TRACK_AGE_MS.saturating_sub(elapsed))
            } else {
                MOTION_DECISION_BUDGET
            };
            if motion_budget.is_zero() {
                return self.refresh_motion(metrics, next).await;
            }
            if static_turn
                && matches!(
                    self.profile,
                    TurnProfile::MinimalEffort | TurnProfile::Adaptive
                )
            {
                prefix.prefer_fast_action();
            }
            // The lab's single-frame ablation must actually change animated
            // trials. Production adaptive turns retain all temporal evidence.
            let single_frame = !curr_webp.is_empty()
                && match self.profile {
                    TurnProfile::CurrentFrame => routine && !speech_anchor,
                    TurnProfile::Adaptive => static_turn,
                    _ => false,
                };
            self.batch_activity = Activity::Idle;
            self.last_turn_dsl.clear();
            self.last_turn_truncated_count = 0;
            // After a passive wait two distinct recent samples already cover
            // the motion interval. Do not upload an older full-size endpoint.
            let trim_history = after_wait
                && passive_visual
                && !single_frame
                && context_frames.len() == 2
                && context_frames[0].frame.webp_bytes != context_frames[1].frame.webp_bytes
                && capture_ntp_ms.saturating_sub(first_preview) <= MOTION_HORIZON_MS
                && previous
                    .as_ref()
                    .is_some_and(|(ts, _)| capture_ntp_ms.saturating_sub(*ts) > MOTION_HORIZON_MS);
            let prev = previous.as_ref().filter(|_| !single_frame && !trim_history);
            metrics.omitted_keyframes += usize::from(trim_history);
            let (prev_capture_ntp_ms, prev_keyframe_webp) = if let Some((original, check)) = repair
            {
                prefix.compare_original(check);
                (None, Some(original))
            } else {
                (
                    prev.map(|(ts, _)| *ts),
                    prev.map(|(_, image)| image.clone()),
                )
            };
            let tail = TemporalVisionBundle {
                visual_control,
                visual_warning: if lost {
                    Some(VisualWarning::TrackLost)
                } else {
                    shortfall
                },
                gesture,
                tracked_target,
                drag_feedback,
                prewarm_watch: observer.is_some() && !after_wait && budget_left,
                fast_watch,
                capture_ntp_ms,
                prev_capture_ntp_ms,
                context_frames: if single_frame {
                    Vec::new()
                } else {
                    context_frames.clone()
                },
                prev_keyframe_webp,
                curr_screen_webp: curr_webp.clone(),
                cursor_crop_2x_webp: crop_webp.clone(),
                inspect_summary: self.pending_inspect_summary.take(),
            };

            metrics.begin_request(&prefix, &tail);
            if let Some(model) = watch_model {
                metrics.fast_model.get_or_insert_with(|| model.to_owned());
                metrics.fast_watches += 1;
            }
            metrics.retries += usize::from(attempt > 0);
            let (tx, mut rx) = mpsc::channel(32);
            let runner = Arc::clone(&self.runner);
            calls.push(ModelCall::Actor(prefix.reasoning_effort()));
            // Dropping this set aborts the worker on preemption, disconnect or actor shutdown.
            let mut worker = JoinSet::new();
            worker.spawn(async move { runner.stream_turn(&prefix, &tail, tx).await });
            let mut saw_inspect = false;
            let mut saw_non_inspect = false;
            let mut safety_boundary = false;
            let mut saw_mutating_action = false;
            let mut observe_first_input = metrics.input_dispatches.is_some();
            let mut passive_wait_sent = false;
            let mut awaiting_cue_followup = false;
            let mut saw_local_verify = false;
            let mut saw_nav_action = false;
            let mut saw_non_nav_edit = false;
            let mut challenged_terminal_reason: Option<String> = None;
            let mut checking_edit = false;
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
            let mut observation_deadline = None;
            let decision_deadline = tokio::time::Instant::now()
                + if fast_watch {
                    WATCH_BUDGET.min(motion_budget)
                } else {
                    motion_budget
                };
            // A retry sees the same observation, not evidence that an earlier gap was fixed.
            let mut accepting_checkpoint =
                !fast_watch && !signals.contains(&OutcomeSignal::PendingWork);

            let mut upstream_err = None;
            let mut receiving = true;
            while receiving || !worker.is_empty() {
                let awaiting_decision = first_action_ms.is_none() && completed_telemetry.is_none();
                let draining_watch = fast_watch && completed_telemetry.is_some();
                let item = tokio::select! {
                    biased;
                    event = self.transport.recv_event() => {
                        self.handle_event(event).await?;
                        if self.state != SessionState::Streaming {
                            return Ok(());
                        }
                        continue;
                    }
                    () = async { tokio::time::sleep_until(decision_deadline).await },
                        if upstream_err.is_none() && (draining_watch
                            || awaiting_decision && (refresh_stalled_motion || fast_watch)) => {
                        worker.abort_all();
                        if draining_watch {
                            break;
                        }
                        // No command or approval to replay.
                        if fast_watch && WATCH_BUDGET <= motion_budget {
                            self.watch_timeouts += 1;
                            metrics.fast_timeouts += 1;
                            return self.handoff_watch(metrics).await;
                        }
                        metrics.fast_handoffs += usize::from(fast_watch);
                        return self.refresh_motion(metrics, next).await;
                    }
                    () = async {
                        tokio::time::sleep_until(observation_deadline.expect("pending observation")).await;
                    }, if observation_deadline.is_some() && completed_telemetry.is_none() => {
                        worker.abort_all();
                        let first_ms = first_action_ms.expect("observation command was dispatched");
                        completed_telemetry = Some(ServerEvent::TelemetryFrame {
                            frame_id: self.batch_seq,
                            outcome_signals: Vec::new(),
                            model_calls: Vec::new(),
                            capture_to_first_action_ms: first_ms,
                            ttft_ms: 0,
                            cached_input_tokens: 0,
                            input_tokens: 0,
                            output_tokens: 0,
                            stage_timings: Some(skydive_proto::StageTimings {
                                capture_ntp_ms,
                                queue_ms,
                                capture_to_ready_ms: queue_ms.saturating_add(u32::try_from(first_ms).unwrap_or(u32::MAX)),
                                observation_cutoff_ms: Some(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX)),
                                ..Default::default()
                            }),
                        });
                        break;
                    }
                    item = rx.recv(), if receiving => {
                        let Some(item) = item else {
                            receiving = false;
                            continue;
                        };
                        item
                    }
                    result = worker.join_next(), if !worker.is_empty() => {
                        upstream_err = match result {
                            Some(Ok(Err(err))) => Some(err.to_string()),
                            Some(Err(err)) => Some(format!("turn worker failed: {err}")),
                            _ => None,
                        };
                        rx.close();
                        continue;
                    }
                };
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
                        let received = if observe_first_input && cmd.mutates_desktop() {
                            observe_first_input = false;
                            Some(Instant::now())
                        } else {
                            None
                        };
                        if observation_deadline.is_some() && saw_inspect {
                            continue;
                        }
                        // A lone wait on a moving screen needs new pixels. An immediately
                        // following action can still form a batch; never cut a held gesture.
                        let motion_wait = matches!(cmd, CommandBody::Sleep { .. })
                            && (!context_frames.is_empty() || tracked_target.is_some())
                            && !speech_anchor
                            && !saw_inspect
                            && !saw_mutating_action;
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
                            if passive_wait_sent && matches!(cmd, CommandBody::Sleep { .. }) {
                                metrics.coalesced_waits += 1;
                            } else if !fast_watch {
                                truncated_commands_dropped = true;
                            }
                            continue;
                        }
                        if fast_watch
                            && !matches!(cmd, CommandBody::Track { .. } | CommandBody::Sleep { .. })
                        {
                            // `inspect` and any out-of-scope output return control.
                            // Never pass the proposed action to Guardian or to the primary.
                            worker.abort_all();
                            return self.handoff_watch(metrics).await;
                        }
                        if cmd.requires_visual_control() && !visual_control {
                            parse_errors.push(
                                "Visual controls are unavailable on this client or frame.".into(),
                            );
                            batch_truncated = true;
                            continue;
                        }
                        // Discard the speculative tail before a second gesture can
                        // invalidate the first one's acknowledgment and measurement.
                        let defer_gesture =
                            visual_control && self.visual.batch.needs_observation(&cmd);
                        if (awaiting_cue_followup
                            && !matches!(
                                cmd,
                                CommandBody::KeyOnCue {
                                    hold_ms: Some(_),
                                    ..
                                }
                            ))
                            || (matches!(cmd, CommandBody::Track { .. }) && saw_non_inspect)
                            || defer_gesture
                        {
                            if defer_gesture {
                                metrics.deferred_gestures += 1;
                                observation_deadline.get_or_insert_with(|| {
                                    tokio::time::Instant::now() + OBSERVATION_DRAIN_GRACE
                                });
                            }
                            batch_truncated = true;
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
                                checking_edit = false;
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
                                && verification_pending
                                && !saw_local_verify
                                && !resume_check
                            {
                                metrics.verification_challenges += 1;
                                challenged_terminal_reason = Some(if checkpoint {
                                    "Verify the result on the fresh screen, not the input acknowledgment. For object placement, confirm the intended object has settled inside the destination. If lost or dropped, locate it again and correct the missing step. Do not blindly repeat or toggle.".to_owned()
                                } else {
                                    checking_edit = true;
                                    VERIFY_EDIT.to_owned()
                                });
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
                        let is_mutating = cmd.mutates_desktop();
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
                        let triggers_boundary_after_emit = text_truncated_here
                            || match &cmd {
                                CommandBody::OpenApp { .. }
                                | CommandBody::FocusApp { .. }
                                | CommandBody::OpenUri { .. } => true,
                                CommandBody::Hotkey { keys } if is_window_launch_hotkey(keys) => {
                                    true
                                }
                                CommandBody::Hotkey { keys } if is_run_dialog_hotkey(keys) => {
                                    awaiting_run_dialog_enter = true;
                                    false
                                }
                                CommandBody::Press { key }
                                    if (awaiting_run_dialog_enter || saw_text_this_turn)
                                        && (key.eq_ignore_ascii_case("enter")
                                            || key.eq_ignore_ascii_case("return")) =>
                                {
                                    true
                                }
                                _ => false,
                            };
                        // A verifier asking for another look cannot also finish
                        // or change the desktop on the pre-wait observation.
                        let passive_wait = (visual_control
                            || self.verification == Verification::Checking
                            || (resume_check && attempt == 0))
                            && !saw_non_inspect
                            && !saw_inspect
                            && matches!(cmd, CommandBody::Sleep { .. });
                        let recheck_alignment = shortfall.is_some()
                            && attempt == 0
                            && !speech_anchor
                            && !saw_non_inspect
                            && !saw_inspect
                            && match &cmd {
                                CommandBody::Press { key } | CommandBody::Hold { target: key } => {
                                    ["space", "return", "enter"]
                                        .iter()
                                        .any(|k| key.eq_ignore_ascii_case(k))
                                }
                                CommandBody::Click { .. } | CommandBody::ClickElement { .. } => {
                                    true
                                }
                                _ => false,
                            };
                        if matches!(cmd, CommandBody::Inspect) {
                            // Throttle redundant `inspect` emissions within the same streamed turn.
                            if saw_inspect {
                                continue;
                            }
                            // Hard guard: suppress consecutive inspect-only loops after 2 turns.
                            if self.consecutive_inspect_turns >= 2 {
                                saw_inspect = true;
                                self.pending_inspect_summary = Some(
                                    "Guard: consecutive inspect limit reached. Use the current screenshot and previously returned UIA nodes. Do not repeat the inspection or replay input to verify a result."
                                        .to_owned(),
                                );
                                continue;
                            }
                        }
                        let disputed =
                            is_act && self.needs_replay_approval(&cmd, saw_mutating_action);
                        let (decision, maybe_check_id) = if disputed {
                            self.guardian
                                .evaluate_disputed_replay(&cmd, &self.latest_action_ctx)
                        } else {
                            self.guardian
                                .evaluate_and_register(&cmd, &self.latest_action_ctx)
                        };
                        // Interactive telemetry is held until dispatch and discarded
                        // on decline or cancellation. A headless prompt is not a dispatch.
                        if replanning
                            && is_mutating
                            && (decision.outcome == SafetyOutcome::Allowed
                                || (self.interactive_approvals
                                    && decision.outcome == SafetyOutcome::ConfirmRequired))
                            && !signals.contains(&OutcomeSignal::RecoveryAction)
                        {
                            signals.push(OutcomeSignal::RecoveryAction);
                        }
                        match decision.outcome {
                            SafetyOutcome::Allowed => {
                                if terminal && can_review && verdict.is_none() {
                                    pending_claim = Some(cmd);
                                    continue;
                                }
                                if recheck_alignment {
                                    worker.abort_all();
                                    metrics.alignment_rechecks += 1;
                                    metrics.fresh_retries += 1;
                                    self.pending_inspect_summary = Some(
                                        "Activation withheld: repeated drags left the source short of the observed destination. Verify the marker is inside the destination on this new screen before releasing, or correct the position first. No activation was sent.".into()
                                    );
                                    self.visual.next = NextObservation::Retry;
                                    return self.request_observation().await;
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
                                if matches!(cmd, CommandBody::VerifyUia { .. }) {
                                    saw_local_verify = true;
                                }
                                let inspecting = matches!(cmd, CommandBody::Inspect);
                                let visual_boundary = cmd.requires_visual_control();
                                passive_wait_sent = passive_wait && !fast_watch;
                                if matches!(cmd, CommandBody::Track { .. })
                                    || (tracked_target.is_some()
                                        && !saw_mutating_action
                                        && (passive_wait || inspecting))
                                {
                                    self.visual.next = NextObservation::Following;
                                } else if fast_watch {
                                    self.visual.next = NextObservation::Handoff;
                                } else if passive_wait
                                    && routine
                                    && !speech_anchor
                                    && challenged_terminal_reason.is_none()
                                {
                                    self.visual.next = NextObservation::AfterWait;
                                }
                                awaiting_cue_followup =
                                    matches!(cmd, CommandBody::KeyOnCue { hold_ms: None, .. });
                                if let (Some(received), Some(dispatches)) =
                                    (received, &mut metrics.input_dispatches)
                                {
                                    dispatches.push(InputDispatch {
                                        batch_seq: self.batch_seq,
                                        received,
                                        approved: Instant::now(),
                                    });
                                }
                                self.emit_ready_command(cmd, capture_ntp_ms, frame_generation)
                                    .await?;
                                if awaiting_cue_followup {
                                    // Give the model time to finish the optional conditional
                                    // follow-up while the client is watching for the first cue.
                                    observation_deadline =
                                        Some(tokio::time::Instant::now() + Duration::from_secs(1));
                                } else if inspecting
                                    || motion_wait
                                    || visual_boundary
                                    || passive_wait
                                {
                                    let grace =
                                        tokio::time::Instant::now() + OBSERVATION_DRAIN_GRACE;
                                    observation_deadline.get_or_insert(if fast_watch {
                                        grace.min(decision_deadline)
                                    } else {
                                        grace
                                    });
                                } else {
                                    observation_deadline = None;
                                }
                                if fast_watch
                                    || passive_wait
                                    || terminal
                                    || triggers_boundary_after_emit
                                    || (visual_boundary && !awaiting_cue_followup)
                                {
                                    batch_truncated = true;
                                }
                            }
                            SafetyOutcome::Blocked => {
                                safety_boundary = true;
                                batch_truncated = true;
                                self.transport
                                    .send_event(ServerEvent::ComputerSafetyFinished {
                                        check_id: format!("blk-{}", self.command_seq),
                                        tier: SafetyTier::Tier1,
                                        outcome: SafetyOutcome::Blocked,
                                        explanation: decision.explanation,
                                        repeat_target: None,
                                    })
                                    .await?;
                            }
                            SafetyOutcome::ConfirmRequired => {
                                // Even an approved command may change the target. Never play
                                // speculative lines that arrived behind the approval prompt.
                                safety_boundary = true;
                                batch_truncated = true;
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
                                        repeat_target: if disputed {
                                            RepeatTarget::for_command(&cmd)
                                        } else {
                                            None
                                        },
                                    })
                                    .await?;
                            }
                            SafetyOutcome::Cancelled => {}
                        }
                    }
                    StreamedTurnItem::ParseError(err) => {
                        if fast_watch && !batch_truncated {
                            worker.abort_all();
                            return self.handoff_watch(metrics).await;
                        }
                        tracing::warn!(error = %err, "skipping malformed DSL line from upstream stream");
                        if visual_control {
                            batch_truncated = true;
                        }
                        if parse_errors.len() < 3 {
                            parse_errors.push(err.to_string());
                        }
                    }
                    StreamedTurnItem::Completed {
                        ttft_ms,
                        usage,
                        mut stage_timings,
                    } => {
                        metrics.complete_request(&usage);
                        let first_ms = first_action_ms.unwrap_or(ttft_ms);
                        stage_timings.capture_ntp_ms = capture_ntp_ms;
                        stage_timings.queue_ms = queue_ms;
                        stage_timings.capture_to_ready_ms =
                            queue_ms.saturating_add(u32::try_from(first_ms).unwrap_or(u32::MAX));
                        completed_telemetry = Some(ServerEvent::TelemetryFrame {
                            frame_id: self.batch_seq,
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

            if needs_review && saw_mutating_action {
                self.origin_reference
                    .capture_once(can_review.then(|| curr_webp.clone()), first_contact)
                    .await;
            }

            if let Some(err_msg) = upstream_err {
                if let Some(ev) = completed_telemetry {
                    self.finish_batch(ev).await?;
                }
                self.transport
                    .send_event(ServerEvent::Error {
                        code: "upstream_error".to_owned(),
                        reason: "copilot_stream_failed".to_owned(),
                        message: err_msg,
                    })
                    .await?;
                self.clear_pending_batch();
                self.state = SessionState::Idle;
                return Ok(());
            }

            if fast_watch && !saw_non_inspect {
                return self.handoff_watch(metrics).await;
            }
            if let Some(reason) = held_input {
                let mut message = verification::intervention(reason);
                if reason == OutcomeSignal::DestinationChanged && can_review {
                    // Drain the actor first. A scope decision cannot approve a terminal claim.
                    let Some(finding) = self
                        .review(Check::Destination, None, &curr_webp, &mut calls, metrics)
                        .await?
                    else {
                        return Ok(());
                    };
                    let scope = finding.signal();
                    let prefix = self.prefix.as_mut().expect("active destination review");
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
                let Some(finding) = self
                    .review(check, Some(&claim), &curr_webp, &mut calls, metrics)
                    .await?
                else {
                    return Ok(());
                };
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
                        if activity == Activity::Input
                            && newer
                            && check == Check::Completion
                            && matches!(finding, Finding::Verdict(_))
                            && let Some((_, before)) = &previous
                        {
                            response_before = Some(before);
                        }
                        self.idle_rejection = Some(Rejection {
                            finding,
                            // An inspection can legitimately require the same key.
                            // Only ask about a delivered action if this host can answer.
                            // Missing or failed receipts are gated separately.
                            disputed_input: if self.interactive_approvals
                                && finding == Finding::Verdict(OutcomeSignal::Unverified)
                                && matches!(claim, CommandBody::Done { .. })
                            {
                                self.last_sent_input
                            } else {
                                None
                            },
                            response: None,
                        });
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
            } else if !safety_boundary {
                // Never release a challenged terminal just because its retry was empty.
                let awaiting_selection = is_act && self.selection.from_ms.is_some();
                let repeated_claim =
                    retrying_rejection && signals.contains(&OutcomeSignal::TerminalHeld);
                if let Some(prefix) = &mut self.prefix {
                    prefix.escalate_effort();
                }
                self.pending_inspect_summary = Some(challenged_terminal_reason.unwrap_or_else(|| {
                    let err_hint = if parse_errors.is_empty() {
                        "empty output".to_owned()
                    } else {
                        parse_errors.join("; ")
                    };
                    format!(
                        "Previous output contained no valid DSL commands ({err_hint}). Emit ONLY raw valid DSL lines (e.g. `click left 500,500`, `text \"...\"`, `hotkey ctrl+s`, `done \"...\"`) with zero prose or markdown."
                    )
                }));
                if attempt == 0 && !awaiting_selection && !repeated_claim {
                    if checking_edit
                        && !speech_anchor
                        && capture_ntp_ms != 0
                        && frame_generation != 0
                        && !curr_webp.is_empty()
                    {
                        self.verification = Verification::Checking;
                    }
                    if visual_control && !speech_anchor {
                        metrics.fresh_retries += 1;
                        self.visual.next = NextObservation::Retry;
                        return self.request_observation().await;
                    }
                    continue;
                }
            }

            // Only compare the input's response area if the retry actually
            // asked for a read. Never retain the pre-input image for another turn.
            if self.batch_activity == Activity::Inspection
                && let Some(before) = response_before
                && let Some(rejection) = &mut self.idle_rejection
            {
                rejection.response =
                    verification::view_change(before.clone(), curr_webp.clone()).await;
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
                self.finish_batch(ev).await?;
            }
            break;
        }

        self.state = SessionState::AwaitingResults;
        Ok(())
    }

    fn needs_replay_approval(&self, command: &CommandBody, within_batch: bool) -> bool {
        let disputed = self.idle_rejection.as_ref().and_then(|r| r.disputed_input);
        let prior = self
            .last_sent_input
            .filter(|&key| (self.confirm_repeats && !within_batch) || disputed == Some(key));
        (prior.is_some() || !self.uncertain_inputs.is_empty())
            && replay_key(command)
                .is_some_and(|key| prior == Some(key) || self.uncertain_inputs.contains(&key))
    }

    async fn emit_ready_command(
        &mut self,
        cmd: CommandBody,
        capture_ntp_ms: u64,
        frame_generation: u64,
    ) -> Result<(), TransportError> {
        self.command_seq += 1;
        let cmd_id = format!("cmd-{}", self.command_seq);
        if self.visual.enabled && capture_ntp_ms != 0 && frame_generation != 0 {
            self.visual.batch.record(&cmd);
        }
        if matches!(cmd, CommandBody::Inspect | CommandBody::OpenUri { .. }) {
            self.pending_inspects.insert(cmd_id.clone());
        }
        self.verification.dispatched(&cmd, &cmd_id);
        if matches!(cmd, CommandBody::Done { .. } | CommandBody::Fail { .. }) {
            self.goal_completed = true;
            self.origin_reference = EditReference::default();
            self.idle_rejection = None;
        }
        if let Some(line) = compact_dsl_for_history(&cmd) {
            let replay_key = replay_key(&cmd);
            if cmd.mutates_desktop() {
                self.batch_activity = Activity::Input;
                self.last_sent_input = replay_key;
            } else if self.batch_activity == Activity::Idle
                && matches!(cmd, CommandBody::Inspect | CommandBody::VerifyUia { .. })
            {
                self.batch_activity = Activity::Inspection;
            }
            self.last_turn_dsl.push(SentAction {
                id: cmd_id.clone(),
                line,
                evidence: ActionEvidence::from_command(&cmd),
                replay_key,
            });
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
