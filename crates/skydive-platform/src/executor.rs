//! Multi-step client execution loop connecting `SkyLink v1` streamed commands to
//! `CoordinateMapper`, `< 1 ms` magnetic click snap, `InputInjector`, speculative `nack` guards,
//! mid-stream watermark resume, and adaptive `16x16` visual settlement.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use skydive_proto::{
    ClientEvent, CommandBody, CommandExecutionResult, CommandTiming, CommandUpdateOp, ContextFrame,
    CoordMode, ExecutionMode, MouseButton, NackReason, PassiveWaitTiming, Point, RepeatTarget,
    SafetyOutcome, ServerEvent, TrackedTarget, VisualGesture,
};
use skydive_transport::ClientTransport;
use tokio::sync::Notify;

use crate::buttons::{ButtonDecision, ButtonPlan, ButtonProgress, ButtonSequence, ButtonWindow};
use crate::capture::{
    CapturedRgbaFrame, ComposedHit, MultiDisplayLayout, build_cursor_crop_payload,
    build_multi_display_frame_payload, current_unix_ms,
};
use crate::coordinates::{CoordinateMapper, DisplayFrameFence, magnetic_snap_logical};
use crate::held_key::HeldKey;
use crate::observation::{
    CaptureScope, MotionWindow, Observation, ObserveUntil, ObservedFrame, motion_previews, preview,
    sleep_budget, target_changed, thumbnail,
};
use crate::settlement::SettlementDetector;
use crate::trace_log::{SessionTraceLogger, TraceRecord, sanitize_command_for_log};
use crate::traits::{
    AccessibilityId, AccessibilityProvider, InputInjector, PlatformError, ScreenCaptureProvider,
};
use crate::visual_control::{DragProbe, MAX_POINTER_AGE_MS, VisualFeedback, VisualSequence};

/// Terminal status returned by [`ClientExecutor::run_goal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutorStatus {
    /// Model emitted `done "<summary>"` and final verification frame was captured.
    Completed,
    /// Guardian paused execution pending user/host confirmation.
    NeedsConfirmation,
    /// Action was hard-blocked by Guardian policy.
    Blocked,
    /// Untagged physical input or double-`Esc` paused/aborted the session.
    PausedByUser,
    /// Reached `max_steps` without receiving `done`.
    MaxStepsReached,
    /// Transport closed or upstream error terminated the session.
    Failed,
}

/// A local request. Converting a sequence to text discards its click authority.
#[derive(Debug, Clone, Copy)]
pub enum ExecutorGoal<'a> {
    Text(&'a str),
    Buttons(ButtonSequence<'a>),
}

impl<'a, T: AsRef<str> + ?Sized> From<&'a T> for ExecutorGoal<'a> {
    fn from(text: &'a T) -> Self {
        Self::Text(text.as_ref())
    }
}

impl<'a> From<ButtonSequence<'a>> for ExecutorGoal<'a> {
    fn from(request: ButtonSequence<'a>) -> Self {
        Self::Buttons(request)
    }
}

/// Summary returned after [`ClientExecutor::run_goal`] finishes.
#[derive(Debug, Clone)]
pub struct ExecutorOutcome {
    /// Terminal status.
    pub status: ExecutorStatus,
    /// Human-readable completion summary or failure/confirmation explanation.
    pub summary: String,
    /// Total atomic commands executed across all turns.
    pub steps_executed: usize,
    /// Only set for a successfully bound explicit sequence. Not a retry instruction.
    pub button_progress: Option<ButtonProgress>,
    /// Total wall-clock duration in milliseconds.
    pub duration_ms: u64,
    /// Latest captured verification frame (WebP bytes), if a capture provider is attached.
    pub final_frame_webp: Option<Bytes>,
    /// Overlay annotation commands emitted during the run.
    pub overlay_commands: Vec<CommandBody>,
    /// Chronological execution trace (`"<dsl> -> ok"` or `"<dsl> -> ERR: ..."`).
    pub trace: Vec<String>,
    /// Filesystem path of the sanitized local JSONL session trace log, if enabled.
    pub trace_log_path: Option<String>,
}

/// Runtime tuning parameters for [`ClientExecutor`].
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct ExecutorConfig {
    /// Active display ID for coordinate mapping and screen capture.
    pub display_id: u16,
    /// Coordinate space emitted by the model.
    pub coord_mode: CoordMode,
    /// Magnetic snap radius in logical pixels (default `4.0`).
    pub snap_radius_px: f32,
    /// Minimum time before accepting visual stability (default `50 ms`).
    pub initial_settle_wait_ms: u64,
    /// Polling interval during adaptive settlement (default `33 ms` = 30 fps).
    pub settle_poll_interval_ms: u64,
    /// Hold post-input settlement while the observed foreground window reports busy.
    pub watch_window_activity: bool,
    /// Hard settlement wait cap (default `800 ms`).
    pub max_settle_wait_ms: u64,
    /// Optional expected frontmost application name for speculative batch guard.
    pub expected_app: Option<String>,
    /// Maximum frame width sent to upstream model.
    pub max_frame_width: u32,
    /// When `true` and multiple displays exist, compose secondary displays as a compact right-hand
    /// thumbnail strip alongside the full-resolution active display (`MultiDisplayComposition`).
    pub multi_display_composition: bool,
    /// Enables lightweight pre-click `ClickPacing` countdown on medium-risk UI controls.
    pub click_pacing_enabled: bool,
    /// Countdown duration in milliseconds for `ClickPacing` before committing a medium-risk click.
    pub click_pacing_ms: u32,
    /// When `true`, attempts background-first semantic OS dispatch (`UIA InvokePattern`/`ValuePattern`
    /// on Windows; `AXPress`/`AXValue` on macOS) before falling back to pointer/keyboard injection.
    pub background_first_dispatch: bool,
    /// When `true`, blacks out password-field pixels before WebP/JPEG encoding (`SecureFieldMask`)
    /// and fails closed when OS Secure Input is active without maskable bounds.
    pub secure_field_mask: bool,
    /// When `true` and `expected_app` is set, restricts capture pixels and AX inspection strictly
    /// to `expected_app`'s window (Private Mode; never falls back to full-screen capture).
    pub private_mode: bool,
    /// Opt in to sampling additional authorized thumbnails while a decision is pending.
    pub sample_during_inference: bool,
    /// Enable bounded visual tracking and cue-gated input on single-display Act goals.
    pub visual_control: bool,
}

impl Default for ExecutorConfig {
    fn default() -> Self {
        Self {
            display_id: 0,
            coord_mode: CoordMode::Normalized1000,
            snap_radius_px: 4.0,
            initial_settle_wait_ms: 50,
            settle_poll_interval_ms: 33,
            watch_window_activity: std::env::var("SKYDIVE_WINDOW_ACTIVITY").is_ok_and(|v| v == "1"),
            max_settle_wait_ms: 800,
            expected_app: None,
            max_frame_width: 1280,
            multi_display_composition: true,
            click_pacing_enabled: true,
            click_pacing_ms: crate::input_guards::DEFAULT_CLICK_PACING_MS,
            background_first_dispatch: false,
            secure_field_mask: true,
            private_mode: false,
            sample_during_inference: std::env::var("SKYDIVE_MOTION_SAMPLING")
                .is_ok_and(|v| v == "1"),
            visual_control: std::env::var("SKYDIVE_VISUAL_CONTROL").is_ok_and(|v| v == "1"),
        }
    }
}

/// Callback for virtual cursor and overlay updates. Focus-guarded text is
/// reported only after dispatch so a rejected write cannot enter a recording.
pub type CommandObserver = Arc<dyn Fn(&CommandBody) + Send + Sync>;

/// Passive instrumentation; the executor remains the only owner of the event stream.
#[derive(Clone, Copy, Debug)]
pub enum ExecutorEvent<'a> {
    Received(&'a ServerEvent),
    Applied(&'a CommandBody),
    PassiveWait {
        batch_seq: u64,
        timing: PassiveWaitTiming,
    },
}

pub type EventObserver = Arc<dyn Fn(ExecutorEvent<'_>) + Send + Sync>;

/// Callback invoked when lightweight `ClickPacing` begins a pre-click countdown near a target.
pub type ClickPacingObserver = Arc<dyn Fn(Point, &str, u32) + Send + Sync>;

#[derive(Clone, Copy)]
enum Activation {
    Click(MouseButton, Point),
    Space,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspection {
    Inline,
    Refresh,
    FinalButtonCheck,
}

#[derive(Default)]
struct PublishedObservation {
    settled_ms: u32,
    webp: Option<Bytes>,
    track_motion: bool,
    passive_wait: Option<PassiveWaitTiming>,
}

/// A click may focus a different application even when the clicked pixels did
/// not change. Only a new decision may authorize typing into that application.
struct PointerFocus {
    batch_seq: u64,
    app: Option<String>,
    provider: Arc<dyn AccessibilityProvider>,
}

impl PointerFocus {
    fn check(&self) -> Result<(), PlatformError> {
        if let Some(app) = self.app.as_deref()
            && !app.is_empty()
            && self.provider.frontmost_app_name().as_deref() == Some(app)
        {
            Ok(())
        } else {
            Err(PlatformError::WindowChanged)
        }
    }
}

/// Bound before the HUD receives a prompt. A matching name or pixel patch
/// cannot transfer the user's decision to a replacement window or control.
struct RepeatGuard {
    provider: Arc<dyn AccessibilityProvider>,
    fence: Arc<DisplayFrameFence>,
    generation: u64,
    target: RepeatTarget,
    window: AccessibilityId,
    element: AccessibilityId,
    hit: Option<skydive_proto::InteractiveNode>,
}

impl RepeatGuard {
    fn check(&self, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        match (&self.hit, at) {
            (Some(node), Some(point)) => {
                if self.provider.identify_button(&self.window, point, node)? != self.element {
                    return Err(PlatformError::StaleTarget);
                }
            }
            (None, None) => {
                let (window, element) = self.provider.focused_input_identity()?;
                if window != self.window || element != self.element {
                    return Err(PlatformError::WindowChanged);
                }
            }
            _ => return Err(PlatformError::StaleTarget),
        }
        if self.fence.current_generation() != self.generation {
            return Err(PlatformError::StaleTarget);
        }
        Ok(())
    }
}

/// Multi-step client execution engine for `open-skydive`.
pub struct ClientExecutor {
    config: ExecutorConfig,
    mapper: CoordinateMapper,
    frame_fence: Arc<DisplayFrameFence>,
    multi_display_layout: Option<MultiDisplayLayout>,
    injector: Arc<dyn InputInjector>,
    accessibility: Option<Arc<dyn AccessibilityProvider>>,
    capture: Option<Arc<dyn ScreenCaptureProvider>>,
    settlement: SettlementDetector,
    decision_frame: Option<CapturedRgbaFrame>,
    decision_generation: u64,
    decision_app: Option<String>,
    button_window: Option<Arc<ButtonWindow>>,
    button_busy: bool,
    crop_for: Option<Inspection>,
    onset: Option<ContextFrame>,
    unconfirmed: Option<Activation>,
    human_interrupted: Arc<AtomicBool>,
    interactive_pause: bool,
    speech_end_ms: Option<Arc<AtomicU64>>,
    ax_wakeup: Arc<Notify>,
    last_cursor_logical: (f32, f32),
    menu_from_ms: Option<u64>,
    last_capture_ms: u32,
    last_encode_ms: u32,
    last_compacted_nodes: Vec<skydive_proto::InteractiveNode>,
    trace_logger: Option<Arc<SessionTraceLogger>>,
    last_opened_uri: Option<String>,
    command_observer: Option<CommandObserver>,
    event_observer: Option<EventObserver>,
    isolated: bool,
    click_pacing_observer: Option<ClickPacingObserver>,
}

impl std::fmt::Debug for ClientExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientExecutor")
            .field("config", &self.config)
            .field("frame_generation", &self.frame_fence.current_generation())
            .field("has_accessibility", &self.accessibility.is_some())
            .field("has_capture", &self.capture.is_some())
            .finish_non_exhaustive()
    }
}

impl ClientExecutor {
    /// Creates a new [`ClientExecutor`].
    pub fn new(
        config: ExecutorConfig,
        mapper: CoordinateMapper,
        injector: Arc<dyn InputInjector>,
        accessibility: Option<Arc<dyn AccessibilityProvider>>,
        capture: Option<Arc<dyn ScreenCaptureProvider>>,
    ) -> Self {
        let initial_display = config.display_id;
        Self {
            config,
            mapper,
            frame_fence: Arc::new(DisplayFrameFence::new(initial_display)),
            multi_display_layout: None,
            injector,
            accessibility,
            capture,
            settlement: SettlementDetector::default(),
            decision_frame: None,
            decision_generation: 0,
            decision_app: None,
            button_window: None,
            button_busy: false,
            crop_for: None,
            onset: None,
            unconfirmed: None,
            human_interrupted: Arc::new(AtomicBool::new(false)),
            interactive_pause: false,
            speech_end_ms: None,
            ax_wakeup: Arc::new(Notify::new()),
            last_cursor_logical: (0.0, 0.0),
            menu_from_ms: None,
            last_capture_ms: 0,
            last_encode_ms: 0,
            last_compacted_nodes: Vec::new(),
            trace_logger: None,
            last_opened_uri: None,
            command_observer: None,
            event_observer: None,
            isolated: false,
            click_pacing_observer: None,
        }
    }

    /// Attaches a callback invoked whenever lightweight `ClickPacing` begins a pre-click countdown.
    #[must_use]
    pub fn with_click_pacing_observer(mut self, observer: ClickPacingObserver) -> Self {
        self.click_pacing_observer = Some(observer);
        self
    }

    /// Attaches an externally shared [`DisplayFrameFence`] (for example from [`crate::LiveCoordinateMapper::fence`]).
    #[must_use]
    pub fn with_frame_fence(mut self, fence: Arc<DisplayFrameFence>) -> Self {
        self.config.display_id = fence.active_display_id();
        self.frame_fence = fence;
        self
    }

    /// Returns the active [`DisplayFrameFence`] protecting cross-display command injection.
    pub fn frame_fence(&self) -> Arc<DisplayFrameFence> {
        Arc::clone(&self.frame_fence)
    }

    /// Switches the executor's active display, incrementing [`DisplayFrameFence`] so any
    /// in-flight commands targeting the previous display are rejected with `StaleFrame`.
    pub fn switch_active_display(&mut self, display_id: u16) -> u64 {
        self.config.display_id = display_id;
        let (gen_id, _) = self.frame_fence.switch_display(display_id);
        gen_id
    }

    /// Attaches a sanitized local JSONL [`SessionTraceLogger`] for full auditability.
    #[must_use]
    pub fn with_trace_logger(mut self, logger: Arc<SessionTraceLogger>) -> Self {
        self.trace_logger = Some(logger);
        self
    }

    /// Attaches a real-time observer called for every executed command (for live GPU overlay updates).
    #[must_use]
    pub fn with_command_observer(mut self, observer: CommandObserver) -> Self {
        self.command_observer = Some(observer);
        self
    }

    #[must_use]
    pub fn with_event_observer(mut self, observer: EventObserver) -> Self {
        self.event_observer = Some(observer);
        self
    }

    /// For simulated or remote desktops with their own providers. Never discover,
    /// focus or launch an application on the machine running this executor.
    #[must_use]
    pub const fn with_isolated_desktop(mut self) -> Self {
        self.isolated = true;
        self
    }

    /// Returns a shared flag that `PhysicalInputMonitor` sets on `< 5 ms` human yield / double-`Esc`.
    pub fn human_interrupt_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.human_interrupted)
    }

    /// Replaces the internal interrupt flag with an externally managed `Arc<AtomicBool>`
    /// (for example shared with a long-lived `Win32PhysicalInputMonitor`).
    #[must_use]
    pub fn with_human_interrupt_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.human_interrupted = flag;
        self
    }

    /// Pair a live HUD with an actor configured for interactive approvals. Headless
    /// hosts instead return `PausedByUser` or `NeedsConfirmation` without waiting.
    #[must_use]
    pub fn with_interactive_controls(mut self, observer: EventObserver) -> Self {
        self.interactive_pause = true;
        self.event_observer = Some(observer);
        self
    }

    #[must_use]
    pub fn with_speech_clock(mut self, end_ms: Arc<AtomicU64>) -> Self {
        self.speech_end_ms = Some(end_ms);
        self
    }

    #[must_use]
    pub fn with_speech_onset(mut self, onset: Option<ContextFrame>) -> Self {
        self.onset = onset;
        self
    }

    /// Returns a notifier that AX/UIA focus or value-change listeners can signal to wake
    /// adaptive visual settlement early.
    pub fn ax_wakeup_handle(&self) -> Arc<Notify> {
        Arc::clone(&self.ax_wakeup)
    }

    /// Runs a multi-step goal loop over `transport` until `done`, safety gate, human yield,
    /// or `max_steps` is reached.
    pub async fn run_goal<'a>(
        &mut self,
        transport: &mut ClientTransport,
        goal: impl Into<ExecutorGoal<'a>>,
        mode: ExecutionMode,
        max_steps: u32,
    ) -> ExecutorOutcome {
        self.run_goal_with_start(transport, goal, mode, max_steps, |_| {})
            .await
    }

    /// Execute only a trusted caller's named left clicks, each from a separate
    /// decision. Use a fresh session for this request. No model DSL line or
    /// free-form goal can enable this mode. Completion is not an application
    /// receipt; verify the intended effect separately.
    pub async fn run_button_sequence(
        &mut self,
        transport: &mut ClientTransport,
        request: ButtonSequence<'_>,
        max_steps: u32,
    ) -> ExecutorOutcome {
        self.run_goal(transport, request, ExecutionMode::Act, max_steps)
            .await
    }

    /// Expose a control-only handle to the host after submission. This future remains
    /// the sole receiver for the original goal and all its steering revisions.
    pub async fn run_goal_with_start<'a>(
        &mut self,
        transport: &mut ClientTransport,
        goal: impl Into<ExecutorGoal<'a>>,
        mode: ExecutionMode,
        max_steps: u32,
        started_task: impl FnOnce(tokio::sync::mpsc::Sender<ClientEvent>),
    ) -> ExecutorOutcome {
        let started = Instant::now();
        let request = match goal.into() {
            ExecutorGoal::Text(text) => {
                return self
                    .run_inner(
                        transport,
                        text,
                        mode,
                        max_steps,
                        started_task,
                        None,
                        started,
                    )
                    .await;
            }
            ExecutorGoal::Buttons(request) if mode == ExecutionMode::Act => request,
            ExecutorGoal::Buttons(_) => {
                return self.finish_outcome(
                    ExecutorStatus::Failed,
                    "Button sequences require Act mode.".into(),
                    0,
                    started,
                    None,
                    vec![],
                    vec![],
                );
            }
        };
        let mut plan = match self.bind_buttons(request) {
            Ok(plan) => plan,
            Err((status, reason)) => {
                return self.finish_outcome(status, reason, 0, started, None, vec![], vec![]);
            }
        };
        let mut result = self
            .run_inner(
                transport,
                &request.instruction(),
                ExecutionMode::Act,
                max_steps,
                started_task,
                Some(&mut plan),
                started,
            )
            .await;
        self.button_window = None;
        result.button_progress = Some(plan.progress());
        result
    }

    fn bind_buttons(
        &self,
        request: ButtonSequence<'_>,
    ) -> Result<ButtonPlan, (ExecutorStatus, String)> {
        if self.capture.is_none()
            || !self.config.secure_field_mask
            || self.config.coord_mode != CoordMode::Normalized1000
            || self.mapper.display_count() != 1
            || self.mapper.displays()[0].id != self.config.display_id
            || self.config.background_first_dispatch
            || self
                .config
                .expected_app
                .as_deref()
                .is_some_and(|app| app != request.app)
        {
            return Err((
                ExecutorStatus::Failed,
                "Button sequences require one authorized display, masked capture and direct pointer input.".into(),
            ));
        }
        let provider = self.accessibility.as_deref().ok_or_else(|| {
            (
                ExecutorStatus::Failed,
                "Button sequences require accessibility.".into(),
            )
        })?;
        ButtonPlan::bind(request, provider, self.frame_fence.current_generation())
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    async fn run_inner(
        &mut self,
        transport: &mut ClientTransport,
        goal: &str,
        mode: ExecutionMode,
        max_steps: u32,
        started_task: impl FnOnce(tokio::sync::mpsc::Sender<ClientEvent>),
        mut buttons: Option<&mut ButtonPlan>,
        started: Instant,
    ) -> ExecutorOutcome {
        const EVENT_ID: &str = "exec-ev-1";
        const SUBMISSION_ID: &str = "exec-sub-1";

        self.button_window = buttons.as_ref().map(|plan| plan.window.clone());
        self.button_busy = false;
        if let Some(logger) = &self.trace_logger {
            logger.write_record(TraceRecord {
                ts_unix_ms: current_unix_ms(),
                session_id: String::new(),
                turn: 0,
                step: 0,
                event: "session_start".to_owned(),
                dsl: Some(format!("goal={goal:?} mode={mode:?} max_steps={max_steps}")),
                frontmost_app: self.observe_frontmost_app(),
                normalized_point: None,
                mapped_logical: None,
                snapped_logical: None,
                ok: Some(true),
                error: None,
                exec_ms: None,
                stage_timings: None,
            });
        }

        transport.drain_stale_events();
        self.menu_from_ms = None;
        self.decision_frame = None;
        self.crop_for = None;
        self.unconfirmed = None;
        self.last_compacted_nodes.clear();
        let mut observed_cutoff = transport.cancelled_through();
        let mut latest_webp = self.capture_and_push_frame(transport);
        if self.capture.is_some() && latest_webp.is_none() {
            return self.finish_outcome(
                ExecutorStatus::Failed,
                "No authorized initial screen observation".into(),
                0,
                started,
                None,
                Vec::new(),
                Vec::new(),
            );
        }
        let visual_control = mode == ExecutionMode::Act
            && buttons.is_none()
            && self.config.visual_control
            && self.config.secure_field_mask
            && self.config.coord_mode == CoordMode::Normalized1000
            && self.decision_frame.is_some()
            && (!self.config.multi_display_composition || self.mapper.display_count() == 1)
            && (self.isolated || self.decision_app.is_some());
        let desktop_state = self.desktop_state();
        if let Err(err) = self.check_button_takeover() {
            return self.finish_outcome(
                ExecutorStatus::PausedByUser,
                err.to_string(),
                0,
                started,
                None,
                vec![],
                vec![],
            );
        }
        if let Err(err) = transport
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: EVENT_ID.to_owned(),
                submission_id: SUBMISSION_ID.to_owned(),
                text: goal.to_owned(),
                desktop_state,
                mode,
                steer: false,
                partial: false,
                visual_control,
                target_os: Some(std::env::consts::OS.to_owned()),
                max_steps: Some(max_steps),
            })
            .await
        {
            return self.finish_outcome(
                ExecutorStatus::Failed,
                err.to_string(),
                0,
                started,
                latest_webp,
                Vec::new(),
                Vec::new(),
            );
        }

        started_task(transport.control_sender());
        let mut total_steps = 0usize;
        let mut turns = 0u32;
        let mut consecutive_empty_turns = 0u32;
        let mut batch_results: Vec<CommandExecutionResult> = Vec::new();
        let mut current_batch_seq: u64 = 0;
        let mut accepted = false;
        let mut pointer_focus: Option<PointerFocus> = None;
        let mut pending_repeat = None;
        let mut nacked_batch_seq = None;
        let mut failed_batch_seq: Option<u64> = None;
        let mut overlay_commands = Vec::new();
        let mut trace = Vec::new();
        let mut speech_to_action = None;
        let mut observation: Option<Observation> = None;
        let mut motion = self.motion_window(visual_control, false);
        let mut stale_track = false;
        let mut feedback = visual_control.then(Box::<VisualFeedback>::default);
        let mut held: Option<HeldKey> = None;
        let human = self.human_interrupt_flag();
        let fence = self.frame_fence();
        let mut cancellations = transport.cancellation_watch();

        let input_error = 'events: loop {
            let event = if let Some(key) = &held {
                tokio::select! {
                    biased;
                    _ = cancellations.wait_for(|&last| last >= current_batch_seq) => {
                        drop(held.take());
                        continue;
                    }
                    err = key.limit.interrupted(&human, &fence) => break 'events Some(err),
                    event = transport.recv_event() => event,
                }
            } else if let Some(window) = &mut motion
                && (batch_results.is_empty() || window.target.is_some())
            {
                tokio::select! {
                    biased;
                    _ = cancellations.wait_for(|&last| last >= current_batch_seq), if window.target.is_some() => {
                        motion = None;
                        continue;
                    }
                    event = transport.recv_event() => event,
                    sample = window.sample(&fence, &human) => {
                        let result = sample.and_then(|update| {
                            if let Some(target) = update {
                                self.follow_pointer(current_batch_seq, transport, target)?;
                            }
                            Ok(())
                        });
                        if let Err(err) = result {
                            tracing::warn!(%err, "discarding in-flight motion samples");
                            stale_track |= window.invalidates_track_on_drop();
                            motion = None;
                        }
                        continue;
                    }
                }
            } else {
                transport.recv_event().await
            };
            let Some(event) = event else { break None };
            if buttons.is_some() {
                if event.cancelled_batch().is_some()
                    || matches!(&event, ServerEvent::InputAccepted { client_event_id, submission_id }
                        if accepted || client_event_id != EVENT_ID || submission_id != SUBMISSION_ID)
                {
                    if let Some(observer) = &self.event_observer {
                        observer(ExecutorEvent::Received(&event));
                    }
                    if let Err(err) = self.injector.release_all() {
                        break 'events Some(err);
                    }
                    return self.finish_outcome(
                        ExecutorStatus::PausedByUser,
                        "Button sequence interrupted. Submit a new request to continue.".into(),
                        total_steps,
                        started,
                        latest_webp,
                        overlay_commands,
                        trace,
                    );
                }
                accepted |= matches!(event, ServerEvent::InputAccepted { .. });
            }
            let keep_window = match &event {
                ServerEvent::ComputerCommands { .. } => event.cancelled_batch().is_none(),
                ServerEvent::TelemetryFrame { .. } | ServerEvent::ComputerLabelUpdated { .. } => {
                    true
                }
                ServerEvent::SessionCreated { .. } | ServerEvent::InputAccepted { .. } => {
                    current_batch_seq == 0
                }
                _ => false,
            };
            if !keep_window {
                stale_track |= motion
                    .as_deref()
                    .is_some_and(MotionWindow::invalidates_track_on_drop);
                motion = None;
                if let Some(state) = feedback.as_deref_mut() {
                    state.drag = None;
                    state.miss = None;
                    // An approval does not turn a dependent hold into a new sequence.
                    if !matches!(
                        event,
                        ServerEvent::ComputerSafetyStarted { .. }
                            | ServerEvent::ComputerSafetyFinished { .. }
                    ) {
                        state.reset_batch();
                    }
                }
            }
            // A hold never survives a batch, approval prompt, or inspection.
            if !matches!(&event, ServerEvent::ComputerCommands { batch_seq, .. }
                if *batch_seq == current_batch_seq && event.cancelled_batch().is_none())
                && let Some(key) = held.take()
            {
                if let Err(err) = key.release() {
                    break Some(err);
                }
                observation = None;
            }
            if let Some(batch_seq) = event.cancelled_batch() {
                observed_cutoff = observed_cutoff.max(batch_seq);
                if batch_seq < current_batch_seq {
                    continue;
                }
                if let Some(observer) = &self.event_observer {
                    observer(ExecutorEvent::Received(&event));
                }
                if current_batch_seq != 0
                    && let Err(err) = self.injector.release_all()
                {
                    return self.finish_outcome(
                        ExecutorStatus::Failed,
                        format!("Failed to release inputs on cancellation: {err}"),
                        total_steps,
                        started,
                        latest_webp,
                        overlay_commands,
                        trace,
                    );
                }
                batch_results.clear();
                pending_repeat = None;
                stale_track = false;
                observation = None;
                self.crop_for = None;
                self.onset = None;
                if let ServerEvent::ComputerCommands { updates, .. } = &event
                    && let Some(start_ms) = updates
                        .iter()
                        .map(|u| u.input_video_capture_ntp_ms)
                        .find(|ms| *ms > 0)
                    && let Some(scope) = self.capture_scope(self.config.display_id)
                {
                    // A delayed VAD notification can arrive after the screen has already
                    // changed. Prefer a nearby pre-onset frame over a late pull.
                    let anchor = if let Some(prior) = &self.decision_frame
                        && self.decision_generation == scope.generation
                        && prior.display_id == scope.display_id
                        && prior.capture_ntp_ms <= start_ms
                        && start_ms - prior.capture_ntp_ms <= 100
                    {
                        preview(prior, scope.generation, true)
                    } else {
                        scope
                            .sample(true)
                            .await
                            .and_then(|f| preview(&thumbnail(&f), scope.generation, true))
                    };
                    match anchor {
                        Ok(anchor) => self.onset = Some(anchor),
                        Err(err) => tracing::warn!(%err, "speech onset preview unavailable"),
                    }
                }
                speech_to_action = None;
                nacked_batch_seq = None;
                current_batch_seq = batch_seq;
                continue;
            }
            // Unnumbered events (notably approval prompts) ahead of the cancellation
            // marker belong to the old work too. Never let one finish the new task.
            if observed_cutoff < transport.cancelled_through()
                && !matches!(event, ServerEvent::SessionClosed { .. })
            {
                continue;
            }
            if nacked_batch_seq.is_some()
                && matches!(
                    event,
                    ServerEvent::ComputerSafetyStarted { .. }
                        | ServerEvent::ComputerSafetyFinished { .. }
                )
            {
                continue;
            }
            if self.interactive_pause
                && let ServerEvent::ComputerSafetyFinished {
                    outcome: SafetyOutcome::ConfirmRequired,
                    repeat_target: Some(target),
                    ..
                } = &event
            {
                let binding = self.bind_repeat(*target);
                if observed_cutoff < transport.cancelled_through() {
                    continue;
                }
                pending_repeat = match binding {
                    Ok(guard) => Some(guard),
                    Err(err) => break 'events Some(err),
                };
            }
            if let Some(observer) = &self.event_observer {
                observer(ExecutorEvent::Received(&event));
            }
            if let Err(err) = self.check_button_takeover() {
                break 'events Some(err);
            }
            // A nack can now stop the producer before telemetry. Charge it once on the
            // recovery request, whether or not a trailing telemetry event was queued.
            let turn_ended = match &event {
                ServerEvent::TelemetryFrame { frame_id, .. } => {
                    if *frame_id < current_batch_seq
                        || *frame_id <= observed_cutoff
                        || nacked_batch_seq == Some(*frame_id)
                    {
                        continue;
                    }
                    true
                }
                ServerEvent::ComputerInspectStarted { .. } => nacked_batch_seq.take().is_some(),
                _ => false,
            };
            if turn_ended {
                turns += 1;
                if turns >= max_steps {
                    let _ = self.injector.release_all();
                    return self.finish_outcome(
                        ExecutorStatus::MaxStepsReached,
                        format!("Reached max_steps ({max_steps}) without done."),
                        total_steps,
                        started,
                        latest_webp,
                        overlay_commands,
                        trace,
                    );
                }
            }
            match event {
                ServerEvent::ComputerCommands { batch_seq, updates } => {
                    if batch_seq < current_batch_seq || nacked_batch_seq == Some(batch_seq) {
                        continue;
                    }
                    if current_batch_seq != batch_seq
                        && let Some(state) = feedback.as_deref_mut()
                    {
                        state.reset_batch();
                    }
                    current_batch_seq = batch_seq;
                    if failed_batch_seq == Some(batch_seq) {
                        // A prior command in this streamed batch failed (e.g. out-of-range coordinate);
                        // skip remaining dependent commands in the same batch to avoid typing into the wrong app.
                        continue;
                    }
                    for upd in updates {
                        if batch_seq <= transport.cancelled_through() {
                            break;
                        }
                        if upd.op != CommandUpdateOp::Ready {
                            continue;
                        }
                        let Some(cmd) = upd.command else {
                            continue;
                        };
                        let repeat = pending_repeat.take();
                        if let Some(guard) = &repeat
                            && (RepeatTarget::for_command(&cmd) != Some(guard.target)
                                || guard.generation != fence.current_generation()
                                || fence.validate(upd.frame_generation).is_err())
                        {
                            break 'events Some(PlatformError::StaleTarget);
                        }
                        let mut decision = match buttons.as_deref_mut() {
                            None => ButtonDecision::Allow,
                            Some(_)
                                if !accepted
                                    || self.frame_fence.current_generation()
                                        != self.decision_generation =>
                            {
                                ButtonDecision::Reject
                            }
                            Some(plan) => plan.decision(
                                &cmd,
                                batch_seq,
                                upd.frame_generation,
                                upd.input_video_capture_ntp_ms,
                                self.decision_frame.as_ref().map(|f| f.capture_ntp_ms),
                            ),
                        };
                        if feedback.as_ref().is_some_and(|f| !f.sequence.accepts(&cmd)) {
                            tracing::warn!(batch_seq, "discarding input past visual boundary");
                            break;
                        }
                        if matches!(cmd, CommandBody::KeyOnCue { .. }) {
                            observation = None;
                        }
                        if matches!(
                            cmd,
                            CommandBody::Done { .. }
                                | CommandBody::Fail { .. }
                                | CommandBody::Inspect
                        ) && let Some(key) = held.take()
                        {
                            if let Err(err) = key.release() {
                                break 'events Some(err);
                            }
                            observation = self.observe(ObserveUntil::Settled);
                        }
                        if let CommandBody::Sleep { ms } = &cmd
                            && observation.is_none()
                            && motion.as_ref().is_none_or(|w| w.target.is_none())
                        {
                            // A standalone wait must not incur the longer click-confirmation
                            // timeout. Never shorten an observation already tracking an edit.
                            observation = self.observe(ObserveUntil::IdleWait(sleep_budget(*ms)));
                        }
                        // Age and changed evidence share one read-only recovery.
                        if decision != ButtonDecision::RefreshCompletion
                            && let CommandBody::Done { summary } = &cmd
                        {
                            if decision == ButtonDecision::Reject {
                                break 'events Some(PlatformError::InputInjection(
                                    "Cannot finish without a new observation after all requested clicks.".into()
                                ));
                            }
                            let basis = buttons.as_ref().and_then(|_| self.decision_frame.clone());
                            let decision_busy = self.button_busy;
                            // An instant route or local verification can end the turn
                            // before the usual telemetry / command-results exchange.
                            let terminal_frame = if let Some(job) = observation.take() {
                                tokio::select! {
                                    biased;
                                    () = transport.batch_cancelled(batch_seq) => break,
                                    result = self.finish_observation(transport, Some(job), None) => result.map(|observed| observed.webp),
                                }
                            } else {
                                Ok(self.capture_and_push_frame(transport))
                            };
                            if batch_seq <= transport.cancelled_through() {
                                break;
                            }
                            if mode == ExecutionMode::Act && human.load(Ordering::Acquire) {
                                if self.interactive_pause && buttons.is_none() {
                                    nacked_batch_seq = Some(batch_seq);
                                    batch_results.clear();
                                    if let Err(err) = self.pause_after_takeover(transport).await {
                                        break 'events Some(err);
                                    }
                                    break;
                                }
                                break 'events Some(PlatformError::Interrupted(
                                    NackReason::HumanTakeover,
                                ));
                            }
                            latest_webp = match terminal_frame {
                                Ok(frame) => frame,
                                Err(err) => break 'events Some(err),
                            };
                            if self.capture.is_some() && latest_webp.is_none() {
                                let _ = self.injector.release_all();
                                return self.finish_outcome(
                                    ExecutorStatus::Failed,
                                    "No authorized final screen observation".into(),
                                    total_steps,
                                    started,
                                    None,
                                    overlay_commands,
                                    trace,
                                );
                            }
                            if let Some(plan) = buttons.as_deref_mut() {
                                let (Some(basis), Some(latest)) =
                                    (basis, self.decision_frame.as_ref())
                                else {
                                    break 'events Some(PlatformError::StaleTarget);
                                };
                                decision = plan.check_completion(
                                    &basis,
                                    latest,
                                    decision_busy || self.button_busy,
                                );
                                if decision == ButtonDecision::Reject
                                    || human.load(Ordering::Acquire)
                                    || !ButtonPlan::fresh(upd.input_video_capture_ntp_ms)
                                    || !ButtonPlan::fresh(latest.capture_ntp_ms)
                                    || self.frame_fence.current_generation() != upd.frame_generation
                                {
                                    break 'events Some(PlatformError::StaleTarget);
                                }
                                if batch_seq <= transport.cancelled_through() {
                                    break;
                                }
                            }
                            if decision == ButtonDecision::Allow {
                                let _ = self.injector.release_all();
                                return self.finish_outcome(
                                    ExecutorStatus::Completed,
                                    summary.clone(),
                                    total_steps,
                                    started,
                                    latest_webp,
                                    overlay_commands,
                                    trace,
                                );
                            }
                        }
                        let outside_sequence = decision != ButtonDecision::Allow;
                        if let CommandBody::Fail { reason } = cmd {
                            latest_webp = self.capture_and_push_frame(transport);
                            if batch_seq <= transport.cancelled_through() {
                                break;
                            }
                            let _ = self.injector.release_all();
                            return self.finish_outcome(
                                ExecutorStatus::Failed,
                                reason,
                                total_steps,
                                started,
                                latest_webp,
                                overlay_commands,
                                trace,
                            );
                        }

                        if let Err(stale_reason) = self.frame_fence.validate(upd.frame_generation) {
                            observation = None;
                            motion = None;
                            drop(held.take());
                            nacked_batch_seq = Some(batch_seq);
                            batch_results.clear();
                            let _ = self.injector.release_all();
                            if let Some(logger) = &self.trace_logger {
                                logger.write_record(TraceRecord {
                                    ts_unix_ms: current_unix_ms(),
                                    session_id: String::new(),
                                    turn: turns,
                                    step: total_steps,
                                    event: "nack".to_owned(),
                                    dsl: Some(format!(
                                        "stale_frame cmd_gen={} current_gen={}",
                                        upd.frame_generation,
                                        self.frame_fence.current_generation()
                                    )),
                                    frontmost_app: self.observe_frontmost_app(),
                                    normalized_point: None,
                                    mapped_logical: None,
                                    snapped_logical: None,
                                    ok: Some(false),
                                    error: Some("stale display frame generation".to_owned()),
                                    exec_ms: None,
                                    stage_timings: None,
                                });
                            }
                            latest_webp = self.capture_and_push_frame(transport);
                            let _ = transport
                                .send_event(ClientEvent::ComputerInputNack {
                                    batch_seq,
                                    aborted_from_command_id: upd.id.clone(),
                                    reason: stale_reason,
                                })
                                .await;
                            break;
                        }

                        if let Some(nack_reason) = self.check_speculative_guards() {
                            observation = None;
                            motion = None;
                            drop(held.take());
                            nacked_batch_seq = Some(batch_seq);
                            batch_results.clear();
                            if self.interactive_pause && nack_reason == NackReason::HumanTakeover {
                                if let Err(err) = self.pause_after_takeover(transport).await {
                                    break 'events Some(err);
                                }
                                break;
                            }
                            let _ = self.injector.release_all();
                            let _ = transport
                                .send_event(ClientEvent::ComputerInputNack {
                                    batch_seq,
                                    aborted_from_command_id: upd.id.clone(),
                                    reason: nack_reason,
                                })
                                .await;
                            if nack_reason == NackReason::HumanTakeover {
                                return self.finish_outcome(
                                    ExecutorStatus::PausedByUser,
                                    "Paused due to physical human input.".to_owned(),
                                    total_steps,
                                    started,
                                    latest_webp,
                                    overlay_commands,
                                    trace,
                                );
                            }
                            break;
                        }

                        let exec_start = Instant::now();
                        let frontmost_app = self.observe_frontmost_app();
                        if mode == ExecutionMode::Act
                            && matches!(
                                cmd,
                                CommandBody::Click { .. }
                                    | CommandBody::ClickElement { .. }
                                    | CommandBody::FocusElement { .. }
                                    | CommandBody::TextElement { .. }
                                    | CommandBody::Drag { .. }
                            )
                            && pointer_focus
                                .as_ref()
                                .is_none_or(|scope| scope.batch_seq != batch_seq)
                            && let Some(provider) = &self.accessibility
                        {
                            pointer_focus = Some(PointerFocus {
                                batch_seq,
                                app: frontmost_app.clone(),
                                provider: provider.clone(),
                            });
                        }
                        let keyboard_focus = pointer_focus.as_ref().filter(|scope| {
                            scope.batch_seq == batch_seq
                                && matches!(
                                    cmd,
                                    CommandBody::Text { .. }
                                        | CommandBody::TextElement { .. }
                                        | CommandBody::Press { .. }
                                        | CommandBody::Hotkey { .. }
                                        | CommandBody::Hold { .. }
                                        | CommandBody::KeyOnCue { .. }
                                )
                        });
                        let guarded_text = keyboard_focus.is_some()
                            && matches!(
                                cmd,
                                CommandBody::Text { .. } | CommandBody::TextElement { .. }
                            );
                        let defer_observer = guarded_text || buttons.is_some() || repeat.is_some();
                        if !defer_observer && let Some(observer) = &self.command_observer {
                            observer(&cmd);
                        }
                        let focused_pw = self.is_focused_password();
                        let dsl_line = sanitize_command_for_log(&cmd, focused_pw);
                        let hold_limit = held.as_ref().map(|key| key.limit);
                        let follow = motion.as_ref().and_then(|w| w.target.as_ref());
                        let tracked_click = follow.is_some()
                            && matches!(cmd, CommandBody::Click { point: Some(_), .. });
                        stale_track |= motion.as_ref().is_some_and(|w| w.lost_target);
                        stale_track |= follow.is_some_and(|t| {
                            t.moved_since_decision()
                                || matches!(
                                    cmd,
                                    CommandBody::Click { point: None, .. }
                                        | CommandBody::ClickElement { .. }
                                        | CommandBody::Move { .. }
                                )
                                || t.pointer_expired(current_unix_ms())
                        });
                        if (cmd.mutates_desktop()
                            || matches!(cmd, CommandBody::Move { .. } | CommandBody::Track { .. }))
                            && !tracked_click
                            && let Some(window) = &mut motion
                        {
                            window.target = None;
                        }
                        let second_drag = matches!(cmd, CommandBody::Drag { .. })
                            && feedback
                                .as_ref()
                                .is_some_and(|f| f.batch.gesture == VisualGesture::Dragged);
                        let invalid_visual =
                            (cmd.requires_visual_control() || second_drag || tracked_click)
                                && (!visual_control
                                    || upd.frame_generation != self.decision_generation
                                    || self.decision_frame.as_ref().is_none_or(|f| {
                                        f.capture_ntp_ms != upd.input_video_capture_ntp_ms
                                    })
                                    || matches!(cmd, CommandBody::Track { .. })
                                        && !batch_results.is_empty());
                        let res = if outside_sequence
                            || invalid_visual
                            || feedback
                                .as_ref()
                                .is_some_and(|f| f.batch.needs_observation(&cmd))
                            || stale_track
                                && (cmd.mutates_desktop()
                                    || matches!(
                                        cmd,
                                        CommandBody::Track { .. } | CommandBody::Move { .. }
                                    ))
                            || (matches!(self.unconfirmed, Some(Activation::Space))
                                && matches!(&cmd, CommandBody::Press { key } | CommandBody::Hold { target: key } | CommandBody::KeyOnCue { key, .. } if key.eq_ignore_ascii_case("space")))
                        {
                            Err(PlatformError::StaleTarget)
                        } else if mode == ExecutionMode::DryRun
                            || (mode == ExecutionMode::Guide
                                && matches!(
                                    cmd,
                                    CommandBody::Drag { .. }
                                        | CommandBody::Hold { .. }
                                        | CommandBody::Release
                                ))
                        {
                            match &cmd {
                                CommandBody::Inspect => self
                                    .send_inspect_result(&upd.id, transport, Inspection::Inline)
                                    .await
                                    .map(|()| None),
                                CommandBody::Label { .. }
                                | CommandBody::Box { .. }
                                | CommandBody::Circle { .. }
                                | CommandBody::Line { .. }
                                | CommandBody::Arrow { .. }
                                | CommandBody::Platter { .. }
                                | CommandBody::Ink { .. }
                                | CommandBody::Clear => {
                                    overlay_commands.push(cmd.clone());
                                    Ok(None)
                                }
                                _ => Ok(None),
                            }
                        } else {
                            tokio::select! {
                                biased;
                                () = transport.batch_cancelled(batch_seq) => {
                                    drop(held.take());
                                    break;
                                },
                                err = async { hold_limit.expect("active key").interrupted(&human, &fence).await },
                                    if hold_limit.is_some() => break 'events Some(err),
                                result = self.execute_single_command(
                                    batch_seq,
                                    &upd.id,
                                    &cmd,
                                    upd.input_video_capture_ntp_ms,
                                    upd.frame_generation,
                                    transport,
                                    &mut overlay_commands,
                                    observation.as_ref(),
                                    keyboard_focus,
                                    repeat.as_ref(),
                                    buttons.as_deref_mut(),
                                    &mut held,
                                    motion.as_deref_mut(),
                                    feedback.as_deref_mut(),
                                ) => result,
                            }
                        };
                        if res.is_err()
                            && let Some(key) = held.take()
                            && let Err(err) = key.release()
                        {
                            break 'events Some(err);
                        }
                        if cmd.requires_visual_control() && human.load(Ordering::Acquire) {
                            break 'events Some(PlatformError::InputInjection(
                                "physical input during visual control".into(),
                            ));
                        }
                        if res.is_err() && batch_seq <= transport.cancelled_through() {
                            tracing::debug!(
                                batch_seq,
                                "discarding retired command before accounting"
                            );
                            break;
                        }
                        // Do not replan an approved input against a different target.
                        if repeat.is_some()
                            && let Err(err) = res
                        {
                            break 'events Some(err);
                        }
                        let exec_ms =
                            u32::try_from(exec_start.elapsed().as_millis()).unwrap_or(u32::MAX);
                        total_steps += 1;
                        let norm_pt = match &cmd {
                            CommandBody::Track { point }
                            | CommandBody::Move { point }
                            | CommandBody::Click {
                                point: Some(point), ..
                            } => Some((point.x, point.y)),
                            CommandBody::Drag { to, .. } => Some((to.x, to.y)),
                            _ => None,
                        };
                        match res {
                            Ok(snapped_point) => {
                                if defer_observer && let Some(observer) = &self.command_observer {
                                    observer(&cmd);
                                }
                                if mode == ExecutionMode::Act
                                    && (cmd.mutates_desktop()
                                        || (matches!(cmd, CommandBody::Release)
                                            && hold_limit.is_some()))
                                {
                                    if let Some(state) = feedback.as_deref_mut() {
                                        state.miss = None;
                                        state.batch.record(&cmd);
                                        if state.batch.last_drag.is_none() {
                                            state.drag = None;
                                        }
                                    }
                                    let applied_ms = current_unix_ms();
                                    if let Some(observer) = &self.event_observer {
                                        observer(ExecutorEvent::Applied(&cmd));
                                    }
                                    let activation = match &cmd {
                                        CommandBody::Click { button, .. }
                                        | CommandBody::ClickElement { button, .. } => self
                                            .mapper
                                            .from_global_logical(
                                                self.config.display_id,
                                                self.last_cursor_logical.0,
                                                self.last_cursor_logical.1,
                                            )
                                            .map(|p| Activation::Click(*button, p)),
                                        CommandBody::Press { key }
                                        | CommandBody::Hold { target: key }
                                        | CommandBody::KeyOnCue { key, .. }
                                            if key.eq_ignore_ascii_case("space") =>
                                        {
                                            Some(Activation::Space)
                                        }
                                        CommandBody::Release => self.unconfirmed,
                                        _ => None,
                                    };
                                    observation = self.observe(if activation.is_some() {
                                        ObserveUntil::Activation
                                    } else {
                                        ObserveUntil::Settled
                                    });
                                    self.unconfirmed = observation.as_ref().and(activation);
                                    if let Some(clock) = &self.speech_end_ms
                                        && let end @ 1.. = clock.swap(0, Ordering::AcqRel)
                                    {
                                        speech_to_action =
                                            i64::try_from(i128::from(applied_ms) - i128::from(end))
                                                .ok();
                                    }
                                }
                                trace.push(format!("{dsl_line} -> ok ({exec_ms}ms)"));
                                if let Some(logger) = &self.trace_logger {
                                    logger.write_record(TraceRecord {
                                        ts_unix_ms: current_unix_ms(),
                                        session_id: String::new(),
                                        turn: turns,
                                        step: total_steps,
                                        event: "command".to_owned(),
                                        dsl: Some(dsl_line),
                                        frontmost_app,
                                        normalized_point: norm_pt,
                                        mapped_logical: Some(self.last_cursor_logical),
                                        snapped_logical: snapped_point.map(|p| (p.x, p.y)),
                                        ok: Some(true),
                                        error: None,
                                        exec_ms: Some(exec_ms),
                                        stage_timings: None,
                                    });
                                }
                                batch_results.push(CommandExecutionResult {
                                    command_id: upd.id,
                                    ok: true,
                                    snapped_point,
                                    tracked_target: None,
                                    drag_feedback: None,
                                    error: None,
                                    timing: CommandTiming {
                                        queued_ms: 0,
                                        exec_ms,
                                    },
                                });
                            }
                            Err(mut err) => {
                                if let (Some(plan), Some(provider)) =
                                    (buttons.as_deref_mut(), self.accessibility.as_deref())
                                    && !outside_sequence
                                    && matches!(cmd, CommandBody::Click { .. })
                                    && matches!(err, PlatformError::StaleTarget)
                                {
                                    err = plan.reject_target(provider);
                                }
                                if cmd.requires_visual_control()
                                    || motion.as_ref().is_some_and(|w| w.target.is_some())
                                {
                                    motion = None;
                                    observation = None;
                                }
                                let err_str = err.to_string();
                                let nack = match err {
                                    PlatformError::Interrupted(reason) => Some(reason),
                                    PlatformError::WindowChanged => Some(NackReason::WindowChanged),
                                    PlatformError::StaleTarget => Some(NackReason::StaleFrame),
                                    _ => None,
                                };
                                let log_command = if decision == ButtonDecision::RefreshCompletion {
                                    "stale completion evidence requires a fresh observation"
                                } else if outside_sequence {
                                    "command outside requested button sequence"
                                } else if buttons.is_some()
                                    && nack == Some(NackReason::WindowChanged)
                                {
                                    "button sequence withheld"
                                } else if guarded_text || nack == Some(NackReason::WindowChanged) {
                                    "keyboard input withheld"
                                } else {
                                    &dsl_line
                                };
                                trace.push(format!("{log_command} -> ERR: {err_str}"));
                                if let Some(logger) = &self.trace_logger {
                                    logger.write_record(TraceRecord {
                                        ts_unix_ms: current_unix_ms(),
                                        session_id: String::new(),
                                        turn: turns,
                                        step: total_steps,
                                        event: if nack.is_some() { "nack" } else { "command" }
                                            .into(),
                                        dsl: (nack.is_none() && !guarded_text && !outside_sequence)
                                            .then_some(dsl_line),
                                        frontmost_app,
                                        normalized_point: norm_pt,
                                        mapped_logical: nack
                                            .is_none()
                                            .then_some(self.last_cursor_logical),
                                        snapped_logical: None,
                                        ok: Some(false),
                                        error: Some(err_str.clone()),
                                        exec_ms: Some(exec_ms),
                                        stage_timings: None,
                                    });
                                }
                                if let Some(reason) = nack {
                                    nacked_batch_seq = Some(batch_seq);
                                    batch_results.clear();
                                    observation = None;
                                    motion = None;
                                    let _ = self.injector.release_all();
                                    if let Err(err) = transport
                                        .send_event(ClientEvent::ComputerInputNack {
                                            batch_seq,
                                            aborted_from_command_id: upd.id,
                                            reason,
                                        })
                                        .await
                                    {
                                        tracing::warn!(%err, "target invalidation was not delivered");
                                    }
                                    if reason == NackReason::HumanTakeover {
                                        break 'events Some(err);
                                    }
                                    break;
                                }
                                // An OS error can occur after a partial dispatch.
                                if buttons.is_some() {
                                    break 'events Some(err);
                                }
                                batch_results.push(CommandExecutionResult {
                                    command_id: upd.id,
                                    ok: false,
                                    snapped_point: None,
                                    tracked_target: None,
                                    drag_feedback: None,
                                    error: Some(err_str),
                                    timing: CommandTiming {
                                        queued_ms: 0,
                                        exec_ms,
                                    },
                                });
                                // Abort remaining commands in this streamed batch so subsequent `text`/`press`
                                // actions never type into the wrong window after a failed click/move.
                                failed_batch_seq = Some(batch_seq);
                                break;
                            }
                        }
                    }
                }
                ServerEvent::ComputerInspectStarted { id, .. } => {
                    if let Err(err) = self
                        .send_inspect_result(&id, transport, Inspection::Refresh)
                        .await
                    {
                        break 'events Some(err);
                    }
                    motion = self.motion_window(visual_control, false);
                    stale_track = false;
                }
                ServerEvent::ComputerSafetyFinished {
                    outcome,
                    explanation,
                    ..
                } => match outcome {
                    SafetyOutcome::ConfirmRequired if self.interactive_pause => {
                        let _ = self.injector.release_all();
                    }
                    SafetyOutcome::ConfirmRequired => {
                        let _ = self.injector.release_all();
                        return self.finish_outcome(
                            ExecutorStatus::NeedsConfirmation,
                            explanation,
                            total_steps,
                            started,
                            latest_webp,
                            overlay_commands,
                            trace,
                        );
                    }
                    SafetyOutcome::Blocked => {
                        let _ = self.injector.release_all();
                        return self.finish_outcome(
                            ExecutorStatus::Blocked,
                            explanation,
                            total_steps,
                            started,
                            latest_webp,
                            overlay_commands,
                            trace,
                        );
                    }
                    SafetyOutcome::Allowed | SafetyOutcome::Cancelled => {}
                },
                ServerEvent::TelemetryFrame {
                    frame_id,
                    stage_timings,
                    ..
                } => {
                    let drag = feedback.as_deref_mut().and_then(|state| {
                        state.sequence = VisualSequence::Open;
                        state.drag.take()
                    });
                    failed_batch_seq = None;
                    if batch_results.is_empty() {
                        // An empty settlement is not user steering. Steering
                        // clears the goal's inventory and rejected claims.
                        consecutive_empty_turns += 1;
                        if consecutive_empty_turns > 2 {
                            let _ = self.injector.release_all();
                            return self.finish_outcome(
                                ExecutorStatus::Failed,
                                "Model stopped without emitting actions or an explicit done verification."
                                    .to_owned(),
                                total_steps,
                                started,
                                latest_webp,
                                overlay_commands,
                                trace,
                            );
                        }
                    } else {
                        consecutive_empty_turns = 0;
                    }
                    let batch_exec_ms: u32 = batch_results
                        .iter()
                        .fold(0u32, |acc, r| acc.saturating_add(r.timing.exec_ms));
                    let batch_wait_ms: u32 = batch_results
                        .iter()
                        .fold(0u32, |acc, r| acc.saturating_add(r.timing.queued_ms));
                    let target = motion.as_mut().and_then(|w| w.target.take());
                    let track_app = self.decision_app.clone();
                    if target.is_some() {
                        observation = self.observe(ObserveUntil::IdleWait(Duration::ZERO));
                    }
                    let settled = tokio::select! {
                        biased;
                        () = transport.batch_cancelled(frame_id) => continue,
                        result = self.finish_observation(transport, observation.take(), motion.take()) => result,
                    };
                    let PublishedObservation {
                        settled_ms,
                        webp,
                        track_motion,
                        passive_wait,
                    } = match settled {
                        Ok(value) => value,
                        Err(err) => {
                            let _ = self.injector.release_all();
                            return self.finish_outcome(
                                ExecutorStatus::Failed,
                                err.to_string(),
                                total_steps,
                                started,
                                latest_webp,
                                overlay_commands,
                                trace,
                            );
                        }
                    };
                    let passive_wait = passive_wait.filter(|_| {
                        mode == ExecutionMode::Act
                            && held.is_none()
                            && frame_id == current_batch_seq
                            && frame_id > transport.cancelled_through()
                            && matches!(batch_results.as_slice(), [result] if result.ok)
                    });
                    if let (Some(observer), Some(timing)) = (&self.event_observer, passive_wait) {
                        observer(ExecutorEvent::PassiveWait {
                            batch_seq: current_batch_seq,
                            timing,
                        });
                    }
                    if let Some(logger) = &self.trace_logger {
                        let mut timings = stage_timings.unwrap_or_default();
                        timings.capture_ms = self.last_capture_ms;
                        timings.encode_ms = self.last_encode_ms;
                        timings.wait_to_inject_ms = batch_wait_ms;
                        timings.exec_ms = batch_exec_ms;
                        timings.settle_ms = settled_ms;
                        timings.passive_wait = passive_wait;
                        timings.speech_end_to_first_action_ms = speech_to_action.take();
                        logger.write_record(TraceRecord {
                            ts_unix_ms: current_unix_ms(),
                            session_id: String::new(),
                            turn: turns,
                            step: total_steps,
                            event: "telemetry".to_owned(),
                            dsl: None,
                            frontmost_app: self.observe_frontmost_app(),
                            normalized_point: None,
                            mapped_logical: None,
                            snapped_logical: None,
                            ok: Some(true),
                            error: None,
                            exec_ms: Some(batch_exec_ms),
                            stage_timings: Some(timings),
                        });
                    }
                    if webp.is_some() {
                        if self.menu_from_ms == Some(0) {
                            self.menu_from_ms = None;
                        }
                        latest_webp = webp;
                    }
                    motion = self.motion_window(visual_control, track_motion);
                    stale_track = false;
                    if track_app != self.decision_app
                        && let Some(state) = feedback.as_deref_mut()
                    {
                        state.miss = None;
                    }
                    if let (Some(probe), Some(frame), Some(last)) =
                        (drag, self.decision_frame.as_ref(), batch_results.last_mut())
                        && last.ok
                        && track_app == self.decision_app
                        && self.check_visual_scope(self.decision_generation).is_ok()
                    {
                        last.drag_feedback = probe.measure(frame, self.decision_generation);
                    }
                    if let (Some(mut track), Some(reference), Some(window), Some(last)) = (
                        target,
                        self.decision_frame.as_ref(),
                        motion.as_mut(),
                        batch_results.last_mut(),
                    ) && !track.pointer_expired(current_unix_ms())
                    {
                        let observed_at = reference.capture_ntp_ms;
                        let update = track.observe(reference).and_then(|moved| {
                            if track_app != self.decision_app {
                                return Err(PlatformError::StaleTarget);
                            }
                            if moved {
                                self.follow_pointer(frame_id, transport, track.measured)
                            } else {
                                self.check_visual_scope(track.measured.frame_generation)
                            }
                        });
                        if let Err(err) = update {
                            tracing::warn!(%err, "target lost at observation boundary");
                            last.ok = false;
                            last.error =
                                Some("Visual track lost; reacquire on the current screen.".into());
                        } else {
                            if track.measured.capture_ntp_ms == observed_at {
                                track.begin_turn();
                                last.tracked_target = Some(track.measured);
                            } else {
                                // The sampling gap may straddle a turn. Never publish the
                                // previous measurement or act until a fresh decision.
                                stale_track = true;
                            }
                            window.target = Some(track);
                        }
                    }
                    if let Err(err) = self.check_button_takeover() {
                        break 'events Some(err);
                    }
                    let results = std::mem::take(&mut batch_results);
                    if transport
                        .send_event(ClientEvent::ComputerCommandResults {
                            batch_seq: frame_id,
                            settled_in_ms: settled_ms,
                            results,
                        })
                        .await
                        .is_err()
                    {
                        break None;
                    }
                }
                ServerEvent::Error { message, .. } => {
                    // Mid-stream interruption watermark resume: report any executed commands before failing.
                    if !batch_results.is_empty() {
                        let results = std::mem::take(&mut batch_results);
                        let _ = transport
                            .send_event(ClientEvent::ComputerCommandResults {
                                batch_seq: current_batch_seq,
                                settled_in_ms: 0,
                                results,
                            })
                            .await;
                    }
                    let _ = self.injector.release_all();
                    return self.finish_outcome(
                        ExecutorStatus::Failed,
                        message,
                        total_steps,
                        started,
                        latest_webp,
                        overlay_commands,
                        trace,
                    );
                }
                ServerEvent::SessionClosed { message, .. } => {
                    let _ = self.injector.release_all();
                    return self.finish_outcome(
                        ExecutorStatus::PausedByUser,
                        message,
                        total_steps,
                        started,
                        latest_webp,
                        overlay_commands,
                        trace,
                    );
                }
                _ => {}
            }
        };

        if let Some(key) = held {
            if let Err(err) = key.release() {
                tracing::error!(%err, "key release failed while terminating goal");
            }
        } else if let Err(err) = self.injector.release_all() {
            tracing::error!(%err, "input cleanup failed while terminating goal");
        }
        self.finish_outcome(
            if input_error.is_some() && human.load(Ordering::Acquire) {
                ExecutorStatus::PausedByUser
            } else {
                ExecutorStatus::Failed
            },
            input_error.map_or_else(
                || "transport closed before completion".into(),
                |err| err.to_string(),
            ),
            total_steps,
            started,
            latest_webp,
            overlay_commands,
            trace,
        )
    }

    async fn pause_after_takeover(&self, transport: &ClientTransport) -> Result<(), PlatformError> {
        self.injector.release_all()?;
        transport
            .send_event(ClientEvent::SessionPause)
            .await
            .map_err(|err| {
                tracing::warn!(%err, "desktop pause failed");
                PlatformError::Interrupted(NackReason::HumanTakeover)
            })
    }

    // Both acknowledgements and refreshed inspections can start a model turn.
    // Check again after slow capture or accessibility calls, not just before input.
    fn check_button_takeover(&self) -> Result<(), PlatformError> {
        if self.button_window.is_some() && self.human_interrupted.load(Ordering::Acquire) {
            return Err(PlatformError::InputInjection(
                "physical input interrupted the button sequence".into(),
            ));
        }
        Ok(())
    }

    fn check_speculative_guards(&self) -> Option<NackReason> {
        if self.human_interrupted.load(Ordering::Acquire) {
            return Some(NackReason::HumanTakeover);
        }
        if let (Some(expected), Some(a11y)) = (&self.config.expected_app, &self.accessibility)
            && let Some(app) = a11y.frontmost_app_name()
            && !app.eq_ignore_ascii_case(expected)
        {
            return Some(NackReason::WindowChanged);
        }
        None
    }

    fn bind_repeat(&self, target: RepeatTarget) -> Result<RepeatGuard, PlatformError> {
        let generation = self.frame_fence.current_generation();
        let provider = self
            .accessibility
            .as_ref()
            .ok_or(PlatformError::WindowChanged)?;
        let (window, element, hit) = match target {
            RepeatTarget::Focused => {
                let (window, element) = provider.focused_input_identity()?;
                (window, element, None)
            }
            RepeatTarget::Click { point } => {
                if self.multi_display_layout.as_ref().is_some_and(|layout| {
                    matches!(
                        layout.resolve_point(point),
                        ComposedHit::SwitchDisplay { .. }
                    )
                }) {
                    return Err(PlatformError::StaleTarget);
                }
                let at = self.map_point(point)?;
                let window = provider.foreground_window_identity()?;
                let node = provider
                    .element_at_point(at.0, at.1)?
                    .filter(|node| node.enabled && !node.is_password)
                    .ok_or(PlatformError::StaleTarget)?;
                let element = provider.identify_button(&window, at, &node)?;
                (window, element, Some(node))
            }
        };
        Ok(RepeatGuard {
            provider: provider.clone(),
            fence: self.frame_fence(),
            generation,
            target,
            window,
            element,
            hit,
        })
    }

    #[allow(
        clippy::too_many_lines,
        clippy::too_many_arguments,
        clippy::cast_precision_loss
    )]
    async fn execute_single_command(
        &mut self,
        batch_seq: u64,
        cmd_id: &str,
        cmd: &CommandBody,
        capture_ms: u64,
        generation: u64,
        transport: &ClientTransport,
        overlay_commands: &mut Vec<CommandBody>,
        observation: Option<&Observation>,
        keyboard_focus: Option<&PointerFocus>,
        repeat: Option<&RepeatGuard>,
        mut buttons: Option<&mut ButtonPlan>,
        held: &mut Option<HeldKey>,
        motion: Option<&mut MotionWindow>,
        feedback: Option<&mut VisualFeedback>,
    ) -> Result<Option<Point>, PlatformError> {
        // Only the native hit test knows what a coordinate click actually hit.
        if let Some(before) = self.menu_from_ms {
            if capture_ms > before {
                self.menu_from_ms = None;
            } else if cmd.replaces_selection() {
                return Err(PlatformError::InputInjection(
                    "input withheld after menu selection; check the selection on a fresh screen before editing".into(),
                ));
            }
        }
        // Synchronous accessibility calls can outlast a cancellation on another thread.
        // Recheck at the commit point, not just when the command was dequeued.
        let interrupted = self.human_interrupted.clone();
        let check_batch = || {
            if let Some(focus) = keyboard_focus {
                focus.check()?;
            }
            if batch_seq <= transport.cancelled_through() {
                return Err(PlatformError::InputInjection(
                    "batch cancelled before input dispatch".to_owned(),
                ));
            }
            if interrupted.load(Ordering::Acquire) {
                return Err(PlatformError::Interrupted(NackReason::HumanTakeover));
            }
            Ok(())
        };
        let check_input = |at| {
            if let Some(guard) = repeat {
                guard.check(at)?;
            }
            check_batch()
        };
        if held.is_some() && !HeldKey::permits(cmd) {
            return Err(PlatformError::InputInjection(
                "release the held key first; use hotkey for keyboard chords".into(),
            ));
        }
        if self.isolated
            && matches!(
                cmd,
                CommandBody::OpenApp { .. }
                    | CommandBody::FocusApp { .. }
                    | CommandBody::OpenUri { .. }
            )
        {
            return Err(PlatformError::Unsupported(
                "native app actions on an isolated desktop",
            ));
        }
        match cmd {
            CommandBody::Track { point } => {
                let state = feedback.ok_or(PlatformError::StaleTarget)?;
                let window = motion.ok_or(PlatformError::StaleTarget)?;
                let frame = self
                    .decision_frame
                    .as_ref()
                    .ok_or(PlatformError::StaleTarget)?;
                let target = window.acquire(frame, *point).await?;
                self.follow_pointer(batch_seq, transport, target)?;
                state.sequence = VisualSequence::Closed;
                Ok(None)
            }
            CommandBody::Move { point } => {
                if let Some((gx, gy)) = self.handle_composed_switch_or_map(*point)? {
                    self.last_cursor_logical = (gx, gy);
                    check_batch()?;
                    self.injector.move_cursor(gx, gy)?;
                }
                Ok(None)
            }
            CommandBody::Click { button, point } => {
                if let Some(pt) = point
                    && let Some(layout) = &self.multi_display_layout
                    && let ComposedHit::SwitchDisplay {
                        display_id,
                        relative_point,
                    } = layout.resolve_point(*pt)
                {
                    self.switch_active_display(display_id);
                    if let Some((gx, gy)) = self.mapper.to_global_logical(
                        display_id,
                        relative_point,
                        CoordMode::Normalized1000,
                    ) {
                        self.last_cursor_logical = (gx, gy);
                        check_batch()?;
                        self.injector.move_cursor(gx, gy)?;
                    }
                    let _ = self.capture_and_push_frame(transport);
                    return Ok(None);
                }
                let target_logical = match point {
                    Some(pt) => Some(self.map_point(*pt)?),
                    None => self.injector.cursor_position()?,
                };

                let mut snapped_out = None;
                let mut hit_node = None;
                let final_logical = if let Some((gx, gy)) = target_logical {
                    self.last_cursor_logical = (gx, gy);
                    if let Some(a11y) = &self.accessibility
                        && let Ok(Some(node)) = a11y.element_at_point(gx, gy)
                    {
                        let snapped =
                            magnetic_snap_logical(gx, gy, &node, self.config.snap_radius_px);
                        hit_node = Some(node);
                        if let Some((sx, sy)) = snapped {
                            snapped_out =
                                self.mapper
                                    .from_global_logical(self.config.display_id, sx, sy);
                            self.last_cursor_logical = (sx, sy);
                            Some((sx, sy))
                        } else {
                            Some((gx, gy))
                        }
                    } else {
                        Some((gx, gy))
                    }
                } else {
                    None
                };

                if buttons
                    .as_deref()
                    .is_some_and(|plan| hit_node.as_ref() != plan.expected())
                {
                    return Err(PlatformError::StaleTarget);
                }
                if self.config.click_pacing_enabled
                    && self.config.click_pacing_ms > 0
                    && let Some(node) = &hit_node
                    && crate::input_guards::is_click_pacing_target(&node.name)
                {
                    let norm_pt = point.unwrap_or_else(|| {
                        self.mapper
                            .from_global_logical(
                                self.config.display_id,
                                self.last_cursor_logical.0,
                                self.last_cursor_logical.1,
                            )
                            .unwrap_or(Point::new(500.0, 500.0))
                    });
                    if let Some(obs) = &self.click_pacing_observer {
                        obs(norm_pt, &node.name, self.config.click_pacing_ms);
                    }
                    let deadline = Instant::now()
                        + Duration::from_millis(u64::from(self.config.click_pacing_ms));
                    while Instant::now() < deadline {
                        if self.human_interrupted.load(Ordering::Acquire) {
                            return Err(PlatformError::InputInjection(format!(
                                "click pacing on `{}` cancelled by physical human input",
                                node.name
                            )));
                        }
                        tokio::time::sleep(Duration::from_millis(15)).await;
                    }
                }

                if *button == MouseButton::Left
                    && let Some(node) = &hit_node
                {
                    self.note_menu_item(node, capture_ms);
                }
                let point_to_check = final_logical.unwrap_or(self.last_cursor_logical);
                // Only the typed sequence replaces proximity-based deduplication.
                // The normal pixel preflight and cancellation fence still apply.
                let current = self
                    .check_target(point_to_check, buttons.is_none().then_some(*button))
                    .await?;
                let proof = if let Some(plan) = buttons.as_deref_mut() {
                    plan.check_hit(
                        self.accessibility
                            .as_deref()
                            .ok_or(PlatformError::StaleTarget)?,
                        point_to_check,
                        self.decision_generation,
                    )?;
                    let source = self
                        .decision_frame
                        .as_ref()
                        .ok_or(PlatformError::StaleTarget)?;
                    let checked = current.as_ref().ok_or(PlatformError::StaleTarget)?;
                    if self.frame_fence.current_generation() != self.decision_generation
                        || !ButtonPlan::fresh(source.capture_ntp_ms)
                        || current_unix_ms()
                            .checked_sub(checked.capture_ntp_ms)
                            .is_none_or(|age| age > MAX_POINTER_AGE_MS)
                    {
                        return Err(PlatformError::StaleTarget);
                    }
                    Some((self.mapper.displays()[0], source, checked))
                } else {
                    None
                };
                if let Some(mut track) = motion.and_then(|window| window.target.take()) {
                    self.check_visual_scope(track.measured.frame_generation)?;
                    let current = current.as_ref().ok_or(PlatformError::StaleTarget)?;
                    track.verify_click(
                        self.decision_frame
                            .as_ref()
                            .ok_or(PlatformError::StaleTarget)?,
                        current,
                        snapped_out.or(*point).ok_or(PlatformError::StaleTarget)?,
                    )?;
                    let now = current_unix_ms();
                    if track.pointer_expired(now)
                        || now.abs_diff(current.capture_ntp_ms) > MAX_POINTER_AGE_MS
                    {
                        return Err(PlatformError::StaleTarget);
                    }
                }
                if self.config.background_first_dispatch
                    && held.is_none()
                    && *button == MouseButton::Left
                    && let Some((gx, gy)) = final_logical
                    && let Some(a11y) = &self.accessibility
                {
                    check_input(final_logical)?;
                    match a11y.try_background_invoke(gx, gy) {
                        Ok(true) => return Ok(snapped_out),
                        Ok(false) => {}
                        Err(err) if repeat.is_some() => return Err(err),
                        Err(err) => tracing::warn!(%err, "background click unavailable"),
                    }
                }

                check_input(final_logical)?;
                if let Err(err) = self.injector.click(*button, final_logical) {
                    if let Some(plan) = buttons {
                        plan.dispatch_uncertain();
                        return Err(PlatformError::InputInjection(format!(
                            "Button dispatch uncertain, not retrying: {err}"
                        )));
                    }
                    return Err(err);
                }
                if let (Some(plan), Some((display, source, checked))) = (buttons, proof) {
                    plan.delivered(batch_seq, display, source, checked);
                }
                Ok(snapped_out)
            }
            CommandBody::ClickElement { button, element_id } => {
                let node = self.resolve_indexed_element(*element_id)?;
                if *button == MouseButton::Left {
                    self.note_menu_item(&node, capture_ms);
                }
                let cx = (node.bounds.x as f32) + (node.bounds.width as f32) * 0.5;
                let cy = (node.bounds.y as f32) + (node.bounds.height as f32) * 0.5;
                self.last_cursor_logical = (cx, cy);
                self.check_target((cx, cy), Some(*button)).await?;
                check_batch()?;
                if held.is_none()
                    && *button == MouseButton::Left
                    && let Some(a11y) = &self.accessibility
                    && a11y.try_background_invoke(cx, cy).unwrap_or(false)
                {
                    return Ok(self
                        .mapper
                        .from_global_logical(self.config.display_id, cx, cy));
                }
                check_batch()?;
                self.injector.click(*button, Some((cx, cy)))?;
                Ok(self
                    .mapper
                    .from_global_logical(self.config.display_id, cx, cy))
            }
            CommandBody::FocusElement { element_id } => {
                let node = self.resolve_indexed_element(*element_id)?;
                self.note_menu_item(&node, capture_ms);
                let cx = (node.bounds.x as f32) + (node.bounds.width as f32) * 0.5;
                let cy = (node.bounds.y as f32) + (node.bounds.height as f32) * 0.5;
                self.last_cursor_logical = (cx, cy);
                self.check_target((cx, cy), None).await?;
                check_batch()?;
                self.injector.click(MouseButton::Left, Some((cx, cy)))?;
                Ok(self
                    .mapper
                    .from_global_logical(self.config.display_id, cx, cy))
            }
            CommandBody::TextElement {
                element_id,
                content,
            } => {
                let node = self.resolve_indexed_element(*element_id)?;
                if node.is_password || self.is_secure_input_active() {
                    return Err(PlatformError::InputInjection(
                        "blocked text injection: indexed target or OS secure input is a password field"
                            .to_owned(),
                    ));
                }
                let cx = (node.bounds.x as f32) + (node.bounds.width as f32) * 0.5;
                let cy = (node.bounds.y as f32) + (node.bounds.height as f32) * 0.5;
                self.last_cursor_logical = (cx, cy);
                self.check_target((cx, cy), None).await?;
                check_batch()?;
                self.injector.click(MouseButton::Left, Some((cx, cy)))?;
                check_batch()?;
                if let Some(a11y) = &self.accessibility
                    && a11y.try_background_set_value(content)?
                {
                    return Ok(None);
                }
                let _period_guard = (!self.isolated)
                    .then(|| crate::input_guards::PeriodSubstitutionGuard::enter_for_text(content));
                check_batch()?;
                self.injector.inject_unicode_text(content)?;
                Ok(None)
            }
            CommandBody::Drag { from, to } => {
                if self.config.coord_mode == CoordMode::Normalized1000
                    && let Some(layout) = &self.multi_display_layout
                    && (from.x >= layout.active_norm_x1 || to.x >= layout.active_norm_x1)
                {
                    return Err(PlatformError::StaleTarget);
                }
                let generation = if generation == 0 {
                    self.frame_fence.current_generation()
                } else {
                    generation
                };
                let start = self.map_point(*from)?;
                let end = self.map_point(*to)?;
                let before = self.check_target(start, None).await?;
                if let Some(state) = &feedback {
                    if state.batch.gesture == VisualGesture::Dragged {
                        observation
                            .ok_or(PlatformError::StaleTarget)?
                            .check_drag_path(
                                self.decision_frame
                                    .as_ref()
                                    .ok_or(PlatformError::StaleTarget)?,
                                before.as_ref().ok_or(PlatformError::StaleTarget)?,
                                *from,
                                *to,
                            )?;
                    }
                    self.check_visual_scope(generation)?;
                }
                crate::drag::execute(
                    self.injector.as_ref(),
                    start,
                    end,
                    &mut self.last_cursor_logical,
                    || {
                        check_batch()?;
                        if self.frame_fence.current_generation() != generation {
                            return Err(PlatformError::StaleTarget);
                        }
                        Ok(())
                    },
                )
                .await?;
                if let (Some(state), Some(frame)) = (feedback, before) {
                    state.drag = DragProbe::new(&frame, *from, *to, generation);
                }
                Ok(None)
            }
            CommandBody::Scroll { dy, dx } => {
                // Ensure the cursor is inside the foreground window before scrolling so
                // wheel events always land on the active window rather than an unfocused corner.
                if !self.isolated
                    && let Some((l, t, r, b)) = frontmost_window_rect()
                {
                    let (cx, cy) = self.last_cursor_logical;
                    let inside = cx >= (l as f32)
                        && cx <= (r as f32)
                        && cy >= (t as f32)
                        && cy <= (b as f32);
                    if !inside {
                        let mid_x = ((l + r) as f32) * 0.5;
                        let mid_y = ((t + b) as f32) * 0.5;
                        check_batch()?;
                        self.injector.move_cursor(mid_x, mid_y)?;
                        self.last_cursor_logical = (mid_x, mid_y);
                    }
                }
                check_batch()?;
                self.injector.scroll(*dy, *dx)?;
                Ok(None)
            }
            CommandBody::Text { content } => {
                if self.is_secure_input_active() {
                    return Err(PlatformError::InputInjection(
                        "blocked text injection: OS secure input or password field is active"
                            .to_owned(),
                    ));
                }
                check_input(None)?;
                if self.config.background_first_dispatch
                    && let Some(a11y) = &self.accessibility
                    && a11y.try_background_set_value(content)?
                {
                    return Ok(None);
                }
                let _period_guard = (!self.isolated)
                    .then(|| crate::input_guards::PeriodSubstitutionGuard::enter_for_text(content));
                check_input(None)?;
                self.injector.inject_unicode_text(content)?;
                Ok(None)
            }
            CommandBody::KeyOnCue { key, cue, hold_ms } => {
                if key.is_empty()
                    || key.contains('+')
                    || hold_ms
                        .is_some_and(|ms| !(1..=skydive_proto::dsl::MAX_CUE_HOLD_MS).contains(&ms))
                {
                    return Err(PlatformError::InputInjection(
                        "visual cue requires one key and a bounded hold".into(),
                    ));
                }
                let scope = self
                    .capture_scope(self.config.display_id)
                    .ok_or(PlatformError::StaleTarget)?;
                let state = feedback.ok_or(PlatformError::StaleTarget)?;
                let reference = match &state.sequence {
                    VisualSequence::Tapped(confirmed) => confirmed,
                    VisualSequence::Open => self
                        .decision_frame
                        .as_ref()
                        .ok_or(PlatformError::StaleTarget)?,
                    VisualSequence::Closed => return Err(PlatformError::StaleTarget),
                };
                let guard = || {
                    self.check_visual_scope(scope.generation)?;
                    check_batch()
                };
                let started = Instant::now();
                let confirmed = crate::visual_control::wait_for_cue(
                    &scope,
                    reference,
                    *cue,
                    &mut state.miss,
                    guard,
                )
                .await?;
                guard()?;
                if started.elapsed().as_millis() >= u128::from(cue.timeout_ms)
                    || current_unix_ms().abs_diff(confirmed.capture_ntp_ms) > 100
                {
                    return Err(PlatformError::StaleTarget);
                }
                if let Some(ms) = hold_ms {
                    state.sequence = VisualSequence::Closed;
                    let key = HeldKey::press(&self.injector, key, scope.generation)?;
                    let until = tokio::time::Instant::now() + Duration::from_millis(u64::from(*ms));
                    loop {
                        tokio::select! {
                            biased;
                            err = key.limit.interrupted(&self.human_interrupted, &self.frame_fence) => return Err(err),
                            () = tokio::time::sleep_until(until) => break,
                            () = tokio::time::sleep(Duration::from_millis(50)) => guard()?,
                        }
                    }
                    key.release()?;
                } else {
                    self.injector.press_key(key)?;
                    state.sequence = VisualSequence::Tapped(confirmed);
                }
                Ok(None)
            }
            CommandBody::Press { key } => {
                if key.contains('+') {
                    let parts: Vec<String> = key
                        .split('+')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect();
                    check_input(None)?;
                    self.injector.hotkey(&parts)?;
                } else {
                    check_input(None)?;
                    self.injector.press_key(key)?;
                }
                Ok(None)
            }
            CommandBody::Hotkey { keys } => {
                check_input(None)?;
                self.injector.hotkey(keys)?;
                // Give OS shell launchers (e.g. Win+R Run dialog) time to open & take focus
                // before any immediately following `text` command in the same batch.
                let is_win_run = keys.iter().any(|k| {
                    matches!(
                        k.to_ascii_lowercase().as_str(),
                        "win" | "lwin" | "super" | "meta"
                    )
                }) && keys.iter().any(|k| k.eq_ignore_ascii_case("r"));
                if keys.iter().any(|k| {
                    matches!(
                        k.to_ascii_lowercase().as_str(),
                        "win" | "lwin" | "super" | "meta"
                    )
                }) {
                    let deadline = Instant::now() + Duration::from_millis(300);
                    let mut explorer_focused = false;
                    while Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        if self
                            .observe_frontmost_app()
                            .is_some_and(|a| a.eq_ignore_ascii_case("explorer"))
                        {
                            tokio::time::sleep(Duration::from_millis(40)).await;
                            explorer_focused = true;
                            break;
                        }
                    }
                    if is_win_run && !explorer_focused {
                        return Err(PlatformError::InputInjection(
                            "Win+R Run dialog did not take focus; use open_uri or open_app instead"
                                .to_owned(),
                        ));
                    }
                }
                Ok(None)
            }
            CommandBody::Hold { target } => {
                let generation = self.frame_fence.current_generation();
                if self.is_secure_input_active() {
                    return Err(PlatformError::InputInjection(
                        "blocked key hold: secure input or password field is active".into(),
                    ));
                }
                check_batch()?;
                if self.frame_fence.current_generation() != generation {
                    return Err(PlatformError::StaleTarget);
                }
                *held = Some(HeldKey::press(&self.injector, target, generation)?);
                Ok(None)
            }
            CommandBody::Confirm { .. } | CommandBody::Done { .. } | CommandBody::Fail { .. } => {
                Ok(None)
            }
            CommandBody::Release => {
                if let Some(key) = held.take() {
                    key.release()?;
                } else {
                    self.injector.release_all()?;
                }
                Ok(None)
            }
            CommandBody::Sleep { ms } => {
                let wait = sleep_budget(*ms);
                if held.is_some() {
                    // A moving scene is the expected result of a sustained key.
                    tokio::time::sleep(Duration::from_millis(u64::from(*ms))).await;
                } else if let Some(window) = motion
                    && window.target.is_some()
                {
                    let next_motion = async {
                        loop {
                            if window.target.as_ref().is_none_or(|t| {
                                t.moved_since_decision() && t.measured.stationary_ms.is_some()
                            }) {
                                return Ok(());
                            }
                            if let Some(target) = window
                                .sample(&self.frame_fence, &self.human_interrupted)
                                .await?
                            {
                                return self.follow_pointer(batch_seq, transport, target);
                            }
                        }
                    };
                    if let Ok(result) = tokio::time::timeout(wait, next_motion).await {
                        result?;
                    }
                } else if let Some(job) = observation {
                    let _ = tokio::time::timeout(wait, job.changed.notified()).await;
                } else {
                    tokio::time::sleep(wait).await;
                }
                Ok(None)
            }
            CommandBody::OpenApp { target } => {
                let focus_hint = app_focus_title_hint(target);
                check_batch()?;
                if focus_window_by_title(focus_hint) {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                } else {
                    check_batch()?;
                    launch_os_target(target, false)?;
                    if !self.wait_for_window_and_focus(focus_hint, 1_500).await {
                        return Err(PlatformError::InputInjection(format!(
                            "open_app `{target}` launched but window matching `{focus_hint}` did not take foreground focus"
                        )));
                    }
                }
                Ok(None)
            }
            CommandBody::OpenUri { uri } => {
                let normalized_uri = uri.trim().to_ascii_lowercase();
                if self.last_opened_uri.as_deref() == Some(normalized_uri.as_str()) {
                    return Err(PlatformError::InputInjection(format!(
                        "`{uri}` was already opened; scroll, click, or inspect the visible page instead of repeating open_uri"
                    )));
                }
                let hint = if normalized_uri.starts_with("ms-settings:") {
                    "Settings"
                } else {
                    ""
                };
                check_batch()?;
                launch_os_target(uri, true)?;
                self.last_opened_uri = Some(normalized_uri);
                if hint.is_empty() {
                    self.wait_for_foreground_change(700).await;
                } else {
                    let _ = self.wait_for_window_and_focus(hint, 1_200).await;
                }
                // Automatically attach a bounded UIA snapshot (including below-the-fold Text nodes)
                // so the next model turn can read page values directly without extra scroll turns.
                self.send_inspect_result(cmd_id, transport, Inspection::Inline)
                    .await?;
                Ok(None)
            }
            CommandBody::FocusApp { title } => {
                check_batch()?;
                if !focus_window_by_title(title) {
                    return Err(PlatformError::InputInjection(format!(
                        "no visible window matching `{title}`"
                    )));
                }
                tokio::time::sleep(Duration::from_millis(60)).await;
                Ok(None)
            }
            CommandBody::VerifyUia { expected } => {
                self.verify_frontmost_uia(expected).await?;
                Ok(None)
            }
            CommandBody::Inspect => {
                let inspection = if buttons.is_some_and(|plan| plan.expected().is_none()) {
                    Inspection::FinalButtonCheck
                } else {
                    Inspection::Inline
                };
                self.send_inspect_result(cmd_id, transport, inspection)
                    .await?;
                Ok(None)
            }
            CommandBody::Label { .. }
            | CommandBody::Box { .. }
            | CommandBody::Circle { .. }
            | CommandBody::Line { .. }
            | CommandBody::Arrow { .. }
            | CommandBody::Platter { .. }
            | CommandBody::Ink { .. }
            | CommandBody::Clear => {
                overlay_commands.push(cmd.clone());
                Ok(None)
            }
        }
    }

    fn handle_composed_switch_or_map(
        &mut self,
        point: Point,
    ) -> Result<Option<(f32, f32)>, PlatformError> {
        if let Some(layout) = &self.multi_display_layout
            && let ComposedHit::SwitchDisplay {
                display_id,
                relative_point,
            } = layout.resolve_point(point)
        {
            self.switch_active_display(display_id);
            let mapped = self
                .mapper
                .to_global_logical(display_id, relative_point, CoordMode::Normalized1000)
                .ok_or_else(|| {
                    PlatformError::InputInjection("no display in CoordinateMapper".to_owned())
                })?;
            return Ok(Some(mapped));
        }
        Ok(Some(self.map_point(point)?))
    }

    fn note_menu_item(&mut self, node: &skydive_proto::InteractiveNode, capture_ms: u64) {
        if matches!(node.role.as_str(), "AXMenuItem" | "MenuItem") {
            self.menu_from_ms = Some(capture_ms.max(self.menu_from_ms.unwrap_or_default()));
        }
    }

    fn map_point(&self, point: Point) -> Result<(f32, f32), PlatformError> {
        if self.config.coord_mode == CoordMode::Normalized1000
            && (point.x < 0.0 || point.x > 1000.0 || point.y < 0.0 || point.y > 1000.0)
        {
            return Err(PlatformError::InputInjection(format!(
                "coordinate ({},{}) out of normalized [0, 1000] range; use normalized 0..1000 coordinates, not raw pixels",
                point.x, point.y
            )));
        }
        let resolved_point = if self.config.coord_mode == CoordMode::Normalized1000
            && let Some(layout) = &self.multi_display_layout
        {
            match layout.resolve_point(point) {
                ComposedHit::ActiveDisplay(p) => p,
                ComposedHit::SwitchDisplay { relative_point, .. } => relative_point,
            }
        } else {
            point
        };
        self.mapper
            .to_global_logical(
                self.config.display_id,
                resolved_point,
                self.config.coord_mode,
            )
            .ok_or_else(|| {
                PlatformError::InputInjection("no display in CoordinateMapper".to_owned())
            })
    }

    fn motion_window(&self, continuous: bool, changed: bool) -> Option<Box<MotionWindow>> {
        if !(continuous || changed && self.config.sample_during_inference) {
            return None;
        }
        let mut scope = self.capture_scope(self.config.display_id)?;
        if continuous && !self.isolated {
            scope.motion_app = Some(self.decision_app.clone()?);
        }
        let frame = self.decision_frame.as_ref()?;
        (scope.generation == self.decision_generation)
            .then(|| Box::new(MotionWindow::new(scope, frame, continuous)))
    }

    fn check_visual_scope(&self, generation: u64) -> Result<(), PlatformError> {
        if self.is_secure_input_active()
            || self.multi_display_layout.is_some()
            || (!self.isolated
                && (self.decision_app.is_none()
                    || self.observe_frontmost_app() != self.decision_app))
            || self.check_speculative_guards().is_some()
            || self.decision_generation != generation
            || self.frame_fence.current_generation() != generation
        {
            return Err(PlatformError::StaleTarget);
        }
        Ok(())
    }

    fn follow_pointer(
        &mut self,
        batch: u64,
        transport: &ClientTransport,
        target: TrackedTarget,
    ) -> Result<(), PlatformError> {
        self.check_visual_scope(target.frame_generation)?;
        let (x, y) = self.map_point(target.point)?;
        if target.display_id != self.config.display_id
            || current_unix_ms().abs_diff(target.capture_ntp_ms) > MAX_POINTER_AGE_MS
            || batch <= transport.cancelled_through()
            || self.human_interrupted.load(Ordering::Acquire)
        {
            return Err(PlatformError::StaleTarget);
        }
        self.injector.move_cursor(x, y)?;
        self.last_cursor_logical = (x, y);
        if let Some(observer) = &self.command_observer {
            observer(&CommandBody::Move {
                point: target.point,
            });
        }
        Ok(())
    }

    fn capture_scope(&self, display_id: u16) -> Option<CaptureScope> {
        Some(CaptureScope {
            source: self.capture.clone()?,
            accessibility: self.accessibility.clone(),
            display_id,
            display: self.mapper.display(display_id).copied(),
            generation: self.frame_fence.current_generation(),
            motion_app: None,
            button_window: self.button_window.clone(),
            policy: crate::secure_mask::PrivacyMaskPolicy {
                secure_field_mask: self.config.secure_field_mask,
                fail_closed_on_a11y_error: self.config.secure_field_mask
                    && self.accessibility.is_some(),
                private_target_app: self
                    .config
                    .private_mode
                    .then(|| self.config.expected_app.clone().unwrap_or_default()),
            },
        })
    }

    fn collect_secondary_frames(&self) -> Vec<CapturedRgbaFrame> {
        if !self.config.multi_display_composition
            || self.config.private_mode
            || self.mapper.display_count() <= 1
        {
            return Vec::new();
        }
        self.mapper
            .displays()
            .iter()
            .filter(|d| d.id != self.config.display_id)
            .filter_map(|d| {
                self.capture_scope(d.id)?
                    .read(false)
                    .inspect_err(|err| {
                        tracing::warn!(%err, "secondary display unavailable");
                    })
                    .ok()
            })
            .collect()
    }

    async fn check_target(
        &self,
        (x, y): (f32, f32),
        button: Option<MouseButton>,
    ) -> Result<Option<CapturedRgbaFrame>, PlatformError> {
        let Some(scope) = self.capture_scope(self.config.display_id) else {
            return Ok(None);
        };
        let display = scope.display.ok_or(PlatformError::StaleTarget)?;
        if !(0.0..f64::from(display.logical_width))
            .contains(&(f64::from(x) - f64::from(display.origin_x)))
            || !(0.0..f64::from(display.logical_height))
                .contains(&(f64::from(y) - f64::from(display.origin_y)))
        {
            return Err(PlatformError::StaleTarget);
        }
        let reference = self
            .decision_frame
            .as_ref()
            .ok_or(PlatformError::StaleTarget)?;
        let point = self
            .mapper
            .from_global_logical(scope.display_id, x, y)
            .ok_or(PlatformError::StaleTarget)?;
        if let Some(Activation::Click(previous, at)) = self.unconfirmed
            && button == Some(previous)
            && (point.x - at.x).abs() <= 8.0
            && (point.y - at.y).abs() <= 8.0
        {
            return Err(PlatformError::StaleTarget);
        }
        let current = thumbnail(&scope.sample(true).await?);
        if current.capture_ntp_ms < reference.capture_ntp_ms
            || scope.generation != self.decision_generation
            || scope.generation != self.frame_fence.current_generation()
            || target_changed(reference, &current, point)
        {
            return Err(PlatformError::StaleTarget);
        }
        Ok(Some(current))
    }

    fn capture_and_push_frame(&mut self, transport: &ClientTransport) -> Option<Bytes> {
        let scope = self.capture_scope(self.config.display_id)?;
        let cap_start = Instant::now();
        let mut raw = scope
            .read(self.button_window.is_some())
            .inspect_err(|err| tracing::warn!(%err, "screen unavailable"))
            .ok()?;
        // A cold privacy check can take longer than the entire tracking gap.
        // Pull again under the same policy rather than trusting the old image.
        if self.config.visual_control
            && current_unix_ms().abs_diff(raw.capture_ntp_ms) > MAX_POINTER_AGE_MS
        {
            raw = scope
                .read(true)
                .inspect_err(|err| tracing::warn!(%err, "fresh tracking anchor unavailable"))
                .ok()?;
            if current_unix_ms().abs_diff(raw.capture_ntp_ms) > MAX_POINTER_AGE_MS {
                tracing::warn!("tracking anchor is stale after refresh");
                return None;
            }
        }
        self.last_capture_ms = u32::try_from(cap_start.elapsed().as_millis()).unwrap_or(u32::MAX);
        self.publish_frame(transport, ObservedFrame::new(raw), scope.generation, &[])
            .inspect_err(|err| tracing::warn!(%err, "screen held"))
            .ok()
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn publish_frame(
        &mut self,
        transport: &ClientTransport,
        frame: ObservedFrame,
        generation: u64,
        samples: &[CapturedRgbaFrame],
    ) -> Result<Bytes, PlatformError> {
        let raw = &frame.full;
        let secondary = self.collect_secondary_frames();
        let enc_start = Instant::now();
        let (payload, _, layout) = build_multi_display_frame_payload(
            raw,
            &secondary,
            &mut self.settlement,
            self.config.max_frame_width,
            generation,
        )?;
        // A missing optional signal does not cancel a positive busy report.
        if let Some(window) = &self.button_window
            && let Some(busy) = window.busy(self.accessibility.as_deref())?
        {
            self.button_busy = busy;
        }
        if self.frame_fence.current_generation() != generation
            || raw.display_id != self.config.display_id
        {
            return Err(PlatformError::StaleTarget);
        }
        self.last_encode_ms = u32::try_from(enc_start.elapsed().as_millis()).unwrap_or(u32::MAX);
        self.multi_display_layout = layout;
        let current = frame.thumbnail;
        let mut motion = if !samples.is_empty()
            && let Some(prior) = self.decision_frame.as_ref()
            && self.decision_generation == generation
        {
            motion_previews(prior, &current, generation, samples)?
        } else {
            Vec::new()
        };
        if let (Some(activation), Some(reference)) = (self.unconfirmed, &self.decision_frame) {
            let changed = match activation {
                Activation::Click(_, point) => target_changed(reference, &current, point),
                Activation::Space => reference.rgba != current.rgba,
            };
            if changed || self.decision_generation != generation {
                self.unconfirmed = None;
            }
        }
        self.decision_frame = Some(current);
        self.decision_generation = generation;
        if self.config.visual_control && !self.isolated {
            self.decision_app = self.observe_frontmost_app();
        }
        let webp = payload.webp_bytes.clone();
        // Once no clicks remain, a native-size lossless screen already contains
        // every crop pixel. Keep the crop for targeting, recovery and scaled screens.
        let native_screen = self.multi_display_layout.is_none()
            && (u32::from(payload.width), u32::from(payload.height)) == (raw.width, raw.height);
        if let Some(inspection) = self.crop_for.take()
            && !(inspection == Inspection::FinalButtonCheck && native_screen)
        {
            let cursor = self
                .mapper
                .from_global_logical(
                    raw.display_id,
                    self.last_cursor_logical.0,
                    self.last_cursor_logical.1,
                )
                .ok_or(PlatformError::StaleTarget)?;
            let cx = (f64::from(cursor.x) * f64::from(raw.width - 1) / 1000.0).round() as u32;
            let cy = (f64::from(cursor.y) * f64::from(raw.height - 1) / 1000.0).round() as u32;
            transport.push_cursor_crop(build_cursor_crop_payload(raw, cx, cy, 256)?);
        }
        if let Some(onset) = self.onset.take() {
            motion.insert(0, onset);
        }
        transport.push_observation(payload, motion);
        Ok(webp)
    }

    async fn send_inspect_result(
        &mut self,
        id: &str,
        transport: &ClientTransport,
        inspection: Inspection,
    ) -> Result<(), PlatformError> {
        // A streamed inspect cannot replace the decision frame of later commands
        // in that same batch. Its crop belongs to the next settled observation.
        if let Some(scope) = self.capture_scope(self.config.display_id) {
            self.crop_for = Some(inspection);
            if inspection == Inspection::Refresh {
                let raw = scope.sample(true).await?;
                self.publish_frame(transport, ObservedFrame::new(raw), scope.generation, &[])?;
            }
        }
        let snap = if let Some(window) = &self.button_window {
            window.inspect(
                self.accessibility.as_deref(),
                self.frame_fence.current_generation(),
            )?
        } else {
            self.accessibility
                .as_ref()
                .and_then(|a11y| a11y.inspect_frontmost().ok())
                .unwrap_or_default()
        };
        let compacted_nodes =
            skydive_proto::compact_accessibility_nodes(&snap.interactive_nodes, snap.window_bounds);
        self.last_compacted_nodes.clone_from(&compacted_nodes);
        self.check_button_takeover()?;
        transport
            .send_event(ClientEvent::ComputerInspectResult {
                id: id.to_owned(),
                frontmost_app: snap.frontmost_app,
                window_bounds: snap.window_bounds,
                focused_element: snap.focused_element,
                interactive_nodes: compacted_nodes,
            })
            .await
            .map_err(|err| PlatformError::Capture(format!("inspect delivery failed: {err}")))
    }

    fn observe(&self, until: ObserveUntil) -> Option<Observation> {
        Some(Observation::start(
            self.capture_scope(self.config.display_id)?,
            self.decision_frame.clone(),
            self.ax_wakeup.clone(),
            &self.config,
            until,
        ))
    }

    async fn finish_observation(
        &mut self,
        transport: &ClientTransport,
        job: Option<Observation>,
        window: Option<Box<MotionWindow>>,
    ) -> Result<PublishedObservation, PlatformError> {
        let Some(job) = job.or_else(|| self.observe(ObserveUntil::Refresh)) else {
            return Ok(PublishedObservation::default());
        };
        let generation = job.generation;
        let started = job.started;
        let mut evidence = job.finish().await?;
        self.last_capture_ms = evidence.capture_ms;
        if let Some(window) = window {
            evidence.motion.extend(window.into_samples(generation));
        }
        let webp = self.publish_frame(transport, evidence.current, generation, &evidence.motion)?;
        Ok(PublishedObservation {
            settled_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
            webp: Some(webp),
            track_motion: evidence.track_motion,
            passive_wait: evidence.passive_wait,
        })
    }

    async fn wait_for_window_and_focus(&self, title_hint: &str, max_wait_ms: u64) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(max_wait_ms) {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if focus_window_by_title(title_hint) {
                tokio::time::sleep(Duration::from_millis(120)).await;
                return true;
            }
        }
        false
    }

    async fn wait_for_foreground_change(&self, max_wait_ms: u64) {
        let before = self.observe_frontmost_app();
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(max_wait_ms) {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let now = self.observe_frontmost_app();
            if now != before && now.as_deref() != Some("unknown") {
                tokio::time::sleep(Duration::from_millis(60)).await;
                return;
            }
        }
    }

    async fn verify_frontmost_uia(&self, expected: &str) -> Result<(), PlatformError> {
        let needle = normalize_verify_text(expected);
        if needle.is_empty() {
            return Ok(());
        }
        let Some(a11y) = &self.accessibility else {
            return Err(PlatformError::Accessibility(
                "no accessibility provider for verify_uia".to_owned(),
            ));
        };
        for attempt in 0..5 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
            let snap = if let Some(window) = &self.button_window {
                window.inspect(Some(a11y.as_ref()), self.frame_fence.current_generation())?
            } else if let Ok(snapshot) = a11y.inspect_frontmost() {
                snapshot
            } else {
                continue;
            };
            if snap
                .focused_element
                .iter()
                .chain(&snap.interactive_nodes)
                .any(|node| normalize_verify_text(&node.name).contains(&needle))
            {
                return Ok(());
            }
        }
        Err(PlatformError::InputInjection(format!(
            "verify_uia did not observe `{expected}` in frontmost window"
        )))
    }

    fn observe_frontmost_app(&self) -> Option<String> {
        self.accessibility
            .as_ref()
            .and_then(|a11y| a11y.frontmost_app_name())
    }

    fn desktop_state(&self) -> Option<String> {
        if self.isolated {
            return None;
        }
        let frontmost = self
            .observe_frontmost_app()
            .unwrap_or_else(|| "unknown".to_owned());
        let visible = list_desktop_window_titles(8);
        (!visible.is_empty()).then(|| {
            format!(
                "frontmost={frontmost} | visible_windows={}",
                visible.join(", ")
            )
        })
    }

    fn resolve_indexed_element(
        &mut self,
        element_id: u32,
    ) -> Result<skydive_proto::InteractiveNode, PlatformError> {
        if self.last_compacted_nodes.is_empty()
            && let Some(a11y) = &self.accessibility
            && let Ok(snap) = a11y.inspect_frontmost()
        {
            self.last_compacted_nodes = skydive_proto::compact_accessibility_nodes(
                &snap.interactive_nodes,
                snap.window_bounds,
            );
        }
        let idx = usize::try_from(element_id.saturating_sub(1)).unwrap_or(usize::MAX);
        self.last_compacted_nodes
            .get(idx)
            .cloned()
            .ok_or_else(|| {
                PlatformError::InputInjection(format!(
                    "element handle #{element_id} out of range (have {} compacted AX/UIA nodes); run `inspect` first",
                    self.last_compacted_nodes.len()
                ))
            })
    }

    fn is_focused_password(&self) -> bool {
        self.accessibility
            .as_ref()
            .is_some_and(|a11y| a11y.is_focused_password())
    }

    fn is_secure_input_active(&self) -> bool {
        crate::input_guards::is_os_secure_input_enabled()
            || self
                .accessibility
                .as_ref()
                .is_some_and(|a11y| a11y.is_secure_input_active())
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_outcome(
        &self,
        status: ExecutorStatus,
        summary: String,
        steps_executed: usize,
        started: Instant,
        final_frame_webp: Option<Bytes>,
        overlay_commands: Vec<CommandBody>,
        trace: Vec<String>,
    ) -> ExecutorOutcome {
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let trace_log_path = self.trace_logger.as_ref().map(|logger| {
            logger.write_record(TraceRecord {
                ts_unix_ms: current_unix_ms(),
                session_id: String::new(),
                turn: 0,
                step: steps_executed,
                event: "session_end".to_owned(),
                dsl: Some(format!("status={status:?} summary={summary:?}")),
                frontmost_app: self.observe_frontmost_app(),
                normalized_point: None,
                mapped_logical: None,
                snapped_logical: None,
                ok: Some(status == ExecutorStatus::Completed),
                error: None,
                exec_ms: u32::try_from(duration_ms).ok(),
                stage_timings: None,
            });
            logger.path().display().to_string()
        });
        ExecutorOutcome {
            status,
            summary,
            steps_executed,
            button_progress: None,
            duration_ms,
            final_frame_webp,
            overlay_commands,
            trace,
            trace_log_path,
        }
    }
}

fn normalize_verify_text(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, ',' | '\u{202a}'..='\u{202e}'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn app_focus_title_hint(target: &str) -> &str {
    match target.trim().to_ascii_lowercase().as_str() {
        "calc" | "calc.exe" | "calculator" => "Calculator",
        "notepad" | "notepad.exe" => "Notepad",
        "settings" | "ms-settings:" => "Settings",
        "mspaint" | "paint" => "Paint",
        "explorer" | "explorer.exe" => "File Explorer",
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe" | "windows powershell" => {
            "PowerShell"
        }
        _ => target.trim(),
    }
}

fn launch_os_target(target: &str, _is_uri: bool) -> Result<(), PlatformError> {
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed.contains(['&', '|', ';', '`', '\r', '\n', '"', '<', '>']) {
        return Err(PlatformError::InputInjection(format!(
            "rejected unsafe launch target `{trimmed}`"
        )));
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows::shell_open_target(trimmed)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(PlatformError::Unsupported("open_app/open_uri"))
    }
}

#[cfg(target_os = "windows")]
fn focus_window_by_title(query: &str) -> bool {
    crate::windows::focus_window_by_title(query)
}

#[cfg(not(target_os = "windows"))]
fn focus_window_by_title(_query: &str) -> bool {
    false
}

#[cfg(target_os = "windows")]
fn list_desktop_window_titles(limit: usize) -> Vec<String> {
    crate::windows::list_visible_window_titles(limit)
}

#[cfg(not(target_os = "windows"))]
fn list_desktop_window_titles(_limit: usize) -> Vec<String> {
    Vec::new()
}

#[cfg(target_os = "windows")]
fn frontmost_window_rect() -> Option<(i32, i32, i32, i32)> {
    crate::windows::frontmost_window_rect()
}

#[cfg(not(target_os = "windows"))]
fn frontmost_window_rect() -> Option<(i32, i32, i32, i32)> {
    None
}
