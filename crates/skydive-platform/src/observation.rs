//! Task-scoped, post-input observation. No screen history is written to disk.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use skydive_proto::{
    ContextFrame, MAX_CONTEXT_FRAMES, MAX_TRACK_AGE_MS, MOTION_HORIZON_MS, PassiveWaitTiming,
    PassiveWaitTrigger, Point, TrackedTarget,
};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use crate::buttons::ButtonWindow;
use crate::capture::{
    CapturedRgbaFrame, build_screen_frame_payload, current_unix_ms, downscale_rgba_if_needed,
};
use crate::coordinates::{DisplayFrameFence, DisplayInfo};
use crate::secure_mask::{
    FramePrivacyVerdict, PrivacyMaskPolicy, apply_privacy_masks_rgba, evaluate_frame_privacy,
    evaluate_snapshot_privacy,
};
use crate::settlement::SettlementDetector;
use crate::traits::{AccessibilityId, AccessibilityProvider, PlatformError, ScreenCaptureProvider};
use crate::visual_control::{
    MAX_GAP_MS, MAX_POINTER_AGE_MS, PendingTracks, TRACK_POLL, TargetTrack,
};

const PREVIEW_EDGE: u32 = 320;
const PULL_TIMEOUT: Duration = Duration::from_secs(1);
const MOTION_POLL: Duration = Duration::from_millis(200);

struct Sample {
    frame: CapturedRgbaFrame,
    activity: Option<WindowActivity>,
}

struct WindowActivity {
    window: AccessibilityId,
    busy: Option<bool>,
}

impl WindowActivity {
    fn read(
        provider: &dyn AccessibilityProvider,
        window: AccessibilityId,
    ) -> Result<Self, PlatformError> {
        let busy = provider.button_window_busy(&window)?;
        Ok(Self { window, busy })
    }
}

#[derive(Default)]
enum ActivityFence {
    #[default]
    Unbound,
    Busy(Arc<AccessibilityId>),
    JustCleared(Arc<AccessibilityId>),
    Settling(Arc<AccessibilityId>),
}

impl ActivityFence {
    async fn start(scope: &CaptureScope, watch: bool) -> Result<Self, PlatformError> {
        let mut fence = Self::default();
        // A short busy signal can disappear during the first full capture.
        if watch && let Some(provider) = scope.accessibility.clone() {
            let first = blocking_read(move || match provider.foreground_window_identity() {
                Ok(window) => WindowActivity::read(provider.as_ref(), window).map(Some),
                Err(PlatformError::Unsupported(_)) => Ok(None),
                Err(err) => Err(err),
            })
            .await?;
            fence.hold(first)?;
        }
        Ok(fence)
    }

    fn delay(&self, interval: Duration, previous: Instant) -> Duration {
        match self {
            // The capture timestamp must advance past the idle report.
            Self::JustCleared(_) => Duration::from_millis(1),
            Self::Busy(_) | Self::Settling(_) => interval.saturating_sub(previous.elapsed()),
            // Crediting read time unconditionally can settle on a transient result.
            Self::Unbound => interval,
        }
    }

    // Busy is a veto, not evidence of success. Once it is reported, only
    // explicit idle on the same window can start a new stability interval.
    fn hold(&mut self, activity: Option<WindowActivity>) -> Result<bool, PlatformError> {
        match self {
            Self::Unbound => {
                if let Some(WindowActivity {
                    window,
                    busy: Some(true),
                }) = activity
                {
                    *self = Self::Busy(Arc::new(window));
                }
            }
            Self::Busy(window) | Self::JustCleared(window) | Self::Settling(window) => {
                let current = activity.ok_or(PlatformError::WindowChanged)?;
                if current.window != **window {
                    return Err(PlatformError::WindowChanged);
                }
                *self = if current.busy == Some(false) {
                    Self::Settling(window.clone())
                } else {
                    Self::Busy(window.clone())
                };
            }
        }
        Ok(matches!(self, Self::Busy(_)))
    }

    async fn sample(
        &mut self,
        scope: &CaptureScope,
        watch: bool,
        after: &mut u64,
        detector: &mut SettlementDetector,
        forced: bool,
    ) -> Result<Option<CapturedRgbaFrame>, PlatformError> {
        // Do not capture pixels we cannot use. Never treat a cached image
        // from before the idle report as a post-idle sample.
        if let Self::Busy(window) = self {
            if forced {
                return Err(PlatformError::Capture(
                    "no post-idle observation before the deadline".into(),
                ));
            }
            let original = window.clone();
            let provider = scope
                .accessibility
                .clone()
                .ok_or(PlatformError::WindowChanged)?;
            let busy = blocking_read(move || provider.button_window_busy(&original)).await?;
            if busy == Some(false) {
                *after = (*after).max(current_unix_ms());
                *self = Self::JustCleared(window.clone());
            }
            return Ok(None);
        }
        let fresh = forced || matches!(self, Self::JustCleared(_));
        let sample = scope.sample_window(fresh, watch).await?;
        if self.hold(sample.activity)? {
            if forced {
                return Err(PlatformError::Capture(
                    "window did not finish processing before the observation deadline".into(),
                ));
            }
            detector.reset_wait();
            *after = (*after).max(sample.frame.capture_ntp_ms);
            return Ok(None);
        }
        if sample.frame.capture_ntp_ms <= *after {
            if forced {
                return Err(PlatformError::Capture(
                    "no fresh frame after input; refusing to reuse a cached observation".into(),
                ));
            }
            return Ok(None);
        }
        *after = sample.frame.capture_ntp_ms;
        Ok(Some(sample.frame))
    }
}

async fn blocking_read<T: Send + 'static>(
    read: impl FnOnce() -> Result<T, PlatformError> + Send + 'static,
) -> Result<T, PlatformError> {
    tokio::time::timeout(PULL_TIMEOUT, tokio::task::spawn_blocking(read))
        .await
        .map_err(|_| PlatformError::Capture("observation capture timed out".into()))?
        .map_err(|err| PlatformError::Capture(format!("capture worker failed: {err}")))?
}

#[derive(Clone)]
pub(crate) struct CaptureScope {
    pub source: Arc<dyn ScreenCaptureProvider>,
    pub accessibility: Option<Arc<dyn AccessibilityProvider>>,
    pub policy: PrivacyMaskPolicy,
    pub display_id: u16,
    pub display: Option<DisplayInfo>,
    pub generation: u64,
    pub motion_app: Option<String>,
    pub button_window: Option<Arc<ButtonWindow>>,
}

impl CaptureScope {
    pub fn read(&self, fresh: bool) -> Result<CapturedRgbaFrame, PlatformError> {
        Ok(self.read_sample(fresh, false)?.frame)
    }

    fn read_sample(&self, fresh: bool, watch_activity: bool) -> Result<Sample, PlatformError> {
        let mut frame = if fresh {
            self.source.capture_fresh(self.display_id)?
        } else {
            self.source.capture_display(self.display_id)?
        };
        if frame.display_id != self.display_id
            || frame.width == 0
            || frame.height == 0
            || u64::from(frame.width) * u64::from(frame.height) != (frame.rgba.len() / 4) as u64
        {
            return Err(PlatformError::Capture(
                "invalid or mismatched display frame".into(),
            ));
        }
        if let Some(expected) = &self.motion_app
            && self
                .accessibility
                .as_ref()
                .and_then(|a| a.frontmost_app_name())
                .as_ref()
                != Some(expected)
        {
            return Err(PlatformError::StaleTarget);
        }
        let mut activity = None;
        let privacy = if let Some(window) = &self.button_window {
            let snapshot = window.inspect(self.accessibility.as_deref(), self.generation)?;
            evaluate_snapshot_privacy(
                &self.policy,
                &snapshot,
                crate::input_guards::is_os_secure_input_enabled(),
            )
        } else if watch_activity && let Some(provider) = self.accessibility.as_deref() {
            match provider.inspect_button_window() {
                Ok((snapshot, window)) => {
                    let privacy = evaluate_snapshot_privacy(
                        &self.policy,
                        &snapshot,
                        crate::input_guards::is_os_secure_input_enabled(),
                    );
                    if matches!(privacy, FramePrivacyVerdict::Allow { .. }) {
                        activity = Some(WindowActivity::read(provider, window)?);
                    }
                    privacy
                }
                Err(PlatformError::Unsupported(_)) => {
                    evaluate_frame_privacy(&self.policy, Some(provider))
                }
                Err(err) => return Err(err),
            }
        } else {
            evaluate_frame_privacy(&self.policy, self.accessibility.as_deref())
        };
        match privacy {
            FramePrivacyVerdict::Hold(reason) => {
                Err(PlatformError::Capture(reason.overlay_message()))
            }
            FramePrivacyVerdict::Allow {
                mask_rects,
                private_keep_rect,
            } => {
                apply_privacy_masks_rgba(&mut frame, self.display, &mask_rects, private_keep_rect);
                Ok(Sample { frame, activity })
            }
        }
    }

    pub async fn sample(&self, fresh: bool) -> Result<CapturedRgbaFrame, PlatformError> {
        Ok(self.sample_window(fresh, false).await?.frame)
    }

    async fn sample_window(
        &self,
        fresh: bool,
        watch_activity: bool,
    ) -> Result<Sample, PlatformError> {
        let scope = self.clone();
        blocking_read(move || scope.read_sample(fresh, watch_activity)).await
    }
}

pub(crate) fn thumbnail(frame: &CapturedRgbaFrame) -> CapturedRgbaFrame {
    let width = if frame.height > frame.width {
        (u64::from(frame.width) * u64::from(PREVIEW_EDGE) / u64::from(frame.height)).max(1)
    } else {
        u64::from(PREVIEW_EDGE)
    };
    let (width, height, rgba) = downscale_rgba_if_needed(
        frame.width,
        frame.height,
        &frame.rgba,
        u32::try_from(width).unwrap_or(PREVIEW_EDGE),
    );
    CapturedRgbaFrame {
        capture_ntp_ms: frame.capture_ntp_ms,
        display_id: frame.display_id,
        width,
        height,
        rgba,
    }
}

pub(crate) fn preview(
    small: &CapturedRgbaFrame,
    generation: u64,
    speech_onset: bool,
) -> Result<ContextFrame, PlatformError> {
    let (mut frame, _) =
        build_screen_frame_payload(small, &mut SettlementDetector::default(), PREVIEW_EDGE)?;
    frame.frame_generation = generation;
    Ok(ContextFrame {
        frame,
        speech_onset,
    })
}

/// Capture one redacted, short-lived anchor on an opt-in microphone onset. The
/// caller drops it unless that utterance becomes a new task.
pub async fn speech_onset_preview(
    source: Arc<dyn ScreenCaptureProvider>,
    accessibility: Arc<dyn AccessibilityProvider>,
    display: DisplayInfo,
) -> Result<ContextFrame, PlatformError> {
    let scope = CaptureScope {
        source,
        accessibility: Some(accessibility),
        display_id: display.id,
        display: Some(display),
        generation: 1,
        motion_app: None,
        button_window: None,
        policy: PrivacyMaskPolicy {
            secure_field_mask: true,
            fail_closed_on_a11y_error: true,
            private_target_app: None,
        },
    };
    preview(
        &thumbnail(&scope.sample(true).await?),
        scope.generation,
        true,
    )
}

const PATCH_RADIUS: u32 = 3;

/// Compare a small neighborhood rather than rejecting a gesture for an unrelated ticker.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation
)]
pub(crate) fn target_changed(
    before: &CapturedRgbaFrame,
    after: &CapturedRgbaFrame,
    point: Point,
) -> bool {
    if (before.display_id, before.width, before.height)
        != (after.display_id, after.width, after.height)
    {
        return true;
    }
    let x = (point.x.clamp(0.0, 1000.0) * (before.width - 1) as f32 / 1000.0).round() as u32;
    let y = (point.y.clamp(0.0, 1000.0) * (before.height - 1) as f32 / 1000.0).round() as u32;
    patch_changed(before, after, x, y, true)
}

fn patch_changed(
    before: &CapturedRgbaFrame,
    after: &CapturedRgbaFrame,
    x: u32,
    y: u32,
    check_center: bool,
) -> bool {
    let mut changed = 0;
    let mut count = 0;
    for row in y.saturating_sub(PATCH_RADIUS)..=(y + PATCH_RADIUS).min(before.height - 1) {
        for col in x.saturating_sub(PATCH_RADIUS)..=(x + PATCH_RADIUS).min(before.width - 1) {
            let offset = (row as usize * before.width as usize + col as usize) * 4;
            if (offset..offset + 3).any(|i| before.rgba[i].abs_diff(after.rgba[i]) > 32) {
                // A small target can occupy only the center pixel after downscaling.
                if check_center && col == x && row == y {
                    return true;
                }
                changed += 1;
            }
            count += 1;
        }
    }
    changed * 4 >= count
}

/// Look for material changes along the control's row and column. Unlike
/// the click point itself, a single changed pixel is not sufficient here.
pub(crate) fn changed_bands(
    before: &CapturedRgbaFrame,
    after: &CapturedRgbaFrame,
    (x, y): (u32, u32),
) -> (bool, bool) {
    let stride = PATCH_RADIUS as usize;
    let row = (0..before.width)
        .step_by(stride)
        .any(|col| patch_changed(before, after, col, y, false));
    let column = (0..before.height)
        .step_by(stride)
        .any(|row| patch_changed(before, after, x, row, false));
    (row, column)
}

/// Keep the masked pixels and the exact thumbnail used for settlement together.
pub(crate) struct ObservedFrame {
    pub full: CapturedRgbaFrame,
    pub thumbnail: CapturedRgbaFrame,
}

impl ObservedFrame {
    pub fn new(full: CapturedRgbaFrame) -> Self {
        Self {
            thumbnail: thumbnail(&full),
            full,
        }
    }
}

pub(crate) struct Evidence {
    pub current: ObservedFrame,
    pub motion: Vec<CapturedRgbaFrame>,
    pub track_motion: bool,
    pub capture_ms: u32,
    pub passive_wait: Option<PassiveWaitTiming>,
    activity: ActivityFence,
}

fn remember_motion(samples: &mut Vec<CapturedRgbaFrame>, sample: CapturedRgbaFrame) {
    if samples.len() >= MAX_CONTEXT_FRAMES - 1 {
        samples.remove(0);
    }
    samples.push(sample);
}

impl Evidence {
    fn refresh(&mut self, frame: CapturedRgbaFrame) -> Result<(), PlatformError> {
        if frame.capture_ntp_ms <= self.current.full.capture_ntp_ms {
            return Err(PlatformError::Capture(
                "post-stream frame was not refreshed".into(),
            ));
        }
        let latest = ObservedFrame::new(frame);
        let previous = std::mem::replace(&mut self.current, latest);
        if previous.thumbnail.rgba != self.current.thumbnail.rgba {
            remember_motion(&mut self.motion, previous.thumbnail);
            self.track_motion = true;
        }
        if let Some(wait) = &mut self.passive_wait {
            wait.refreshed_after_stream = true;
        }
        Ok(())
    }
}

/// Sample the gap between decisions, not just the few polls after injection.
/// This window is polled only while the executor awaits the next command.
pub(crate) struct MotionWindow {
    scope: CaptureScope,
    detector: SettlementDetector,
    origin: u64,
    after: u64,
    next: tokio::time::Instant,
    samples: VecDeque<CapturedRgbaFrame>,
    continuous: bool,
    prepared: Option<PendingTracks>,
    pub target: Option<Box<TargetTrack>>,
    pub lost_target: bool,
}

impl MotionWindow {
    pub fn invalidates_track_on_drop(&self) -> bool {
        self.target.is_some() || self.lost_target
    }

    pub fn new(scope: CaptureScope, reference: &CapturedRgbaFrame, continuous: bool) -> Self {
        let mut detector = SettlementDetector::default();
        detector.push_rgba_frame(
            reference.width as usize,
            reference.height as usize,
            &reference.rgba,
        );
        Self {
            scope,
            detector,
            origin: reference.capture_ntp_ms,
            after: reference.capture_ntp_ms,
            next: tokio::time::Instant::now() + if continuous { TRACK_POLL } else { MOTION_POLL },
            samples: if continuous {
                VecDeque::from([reference.clone()])
            } else {
                VecDeque::new()
            },
            continuous,
            prepared: continuous.then(|| PendingTracks::new(reference.capture_ntp_ms)),
            target: None,
            lost_target: false,
        }
    }

    /// The model names a point on the decision frame, not the frame at token
    /// arrival. Replay the gap privately; never inject historical positions.
    pub async fn acquire(
        &mut self,
        reference: &CapturedRgbaFrame,
        point: Point,
    ) -> Result<TrackedTarget, PlatformError> {
        if reference.capture_ntp_ms != self.origin || reference.display_id != self.scope.display_id
        {
            return Err(PlatformError::StaleTarget);
        }
        let mut track = Box::new(TargetTrack::new(reference, point, self.scope.generation)?);
        let prepared = self.prepared.take();
        if self
            .samples
            .front()
            .is_some_and(|s| s.capture_ntp_ms.saturating_sub(self.origin) > MAX_GAP_MS)
        {
            prepared.ok_or(PlatformError::StaleTarget)?.bind(
                &mut track,
                reference,
                self.samples.back().ok_or(PlatformError::StaleTarget)?,
            )?;
        } else {
            for sample in self
                .samples
                .iter()
                .filter(|s| s.capture_ntp_ms > self.origin)
            {
                track.sample(sample)?;
                tokio::task::yield_now().await;
            }
        }
        let latest = thumbnail(&self.scope.sample(true).await?);
        track.advance(&latest)?;
        self.after = latest.capture_ntp_ms;
        let resolved = track.measured;
        self.target = Some(track);
        Ok(resolved)
    }

    pub async fn sample(
        &mut self,
        fence: &DisplayFrameFence,
        human: &AtomicBool,
    ) -> Result<Option<TrackedTarget>, PlatformError> {
        tokio::time::sleep_until(self.next).await;
        if human.load(Ordering::Acquire) || self.scope.generation != fence.current_generation() {
            return Err(PlatformError::StaleTarget);
        }
        let started = tokio::time::Instant::now();
        let frame = self.scope.sample(false).await?;
        let now = current_unix_ms();
        let received = tokio::time::Instant::now();
        // A queued capture may not sample the screen until the next tick
        // is already due. Pace from the measurement, credit delivery time,
        // and never backdate a cached sample past the start of this read.
        let age_ms = now.saturating_sub(frame.capture_ntp_ms);
        let sampled = received - Duration::from_millis(age_ms).min(received - started);
        self.samples
            .retain(|sample| now.saturating_sub(sample.capture_ntp_ms) <= MOTION_HORIZON_MS);
        self.next = if self.continuous {
            sampled + TRACK_POLL
        } else {
            tokio::time::Instant::now() + MOTION_POLL * 2
        };
        if self.continuous
            && (frame.capture_ntp_ms > now || now.saturating_sub(self.after) > MAX_GAP_MS)
        {
            return Err(PlatformError::StaleTarget);
        }
        if frame.capture_ntp_ms <= self.after || age_ms > MOTION_HORIZON_MS {
            return Ok(None);
        }
        let mut small = thumbnail(&frame);
        if self.continuous {
            if self.samples.back().is_some_and(|prev| {
                (prev.width, prev.height, prev.display_id)
                    != (small.width, small.height, small.display_id)
                    || small.capture_ntp_ms - prev.capture_ntp_ms > MAX_GAP_MS
            }) {
                return Err(PlatformError::StaleTarget);
            }
            if self.target.is_none() {
                let diff = self.detector.push_rgba_frame(
                    small.width as usize,
                    small.height as usize,
                    &small.rgba,
                );
                if diff.dirty_tiles <= 1 && diff.settled {
                    self.next = sampled + TRACK_POLL * 2;
                }
                if diff.is_major_transition || small.capture_ntp_ms - self.origin > MAX_TRACK_AGE_MS
                {
                    self.prepared = None;
                }
                if let (Some(mut pending), Some(prev)) =
                    (self.prepared.clone(), self.samples.back())
                {
                    pending.seed(prev, &small, &diff, self.scope.generation);
                    if !pending.is_empty() {
                        // Keep the last complete bank available if command receipt
                        // wins the select while this CPU-only snapshot is matching.
                        (pending, small) = tokio::task::spawn_blocking(move || {
                            pending.advance(&small);
                            (pending, small)
                        })
                        .await
                        .map_err(|err| {
                            PlatformError::Capture(format!("trajectory worker failed: {err}"))
                        })?;
                    }
                    self.prepared = Some(pending);
                }
            } else {
                self.prepared = None;
            }
            let mut update = None;
            if let Some(target) = &mut self.target {
                match target.observe(&small) {
                    Ok(true) => update = Some(target.measured),
                    Ok(false) => {}
                    Err(PlatformError::StaleTarget) => {
                        // Stop following, but keep collecting authorized changes so
                        // the next decision can recover the object from motion.
                        self.target = None;
                        self.lost_target = true;
                    }
                    Err(err) => return Err(err),
                }
            }
            if self.samples.len() == 60 {
                self.samples.pop_front();
            }
            self.after = small.capture_ntp_ms;
            self.samples.push_back(small);
            return Ok(update);
        }
        self.after = small.capture_ntp_ms;
        // Persistent animation counts here even when the settlement detector
        // has stopped treating it as a reason to block the next command.
        let diff =
            self.detector
                .push_rgba_frame(small.width as usize, small.height as usize, &small.rgba);
        if diff.dirty_tiles > 1 {
            self.next = tokio::time::Instant::now() + MOTION_POLL;
            if self.samples.len() == 12 {
                self.samples.pop_front();
            }
            self.samples.push_back(small);
        }
        Ok(None)
    }

    pub fn into_samples(self, generation: u64) -> VecDeque<CapturedRgbaFrame> {
        if self.scope.generation == generation {
            self.samples
        } else {
            VecDeque::new()
        }
    }
}

/// Keep at most one representative from each half of the interval. With the
/// previous and current endpoints, thirds approximate evenly spaced evidence.
pub(crate) fn motion_previews(
    prior: &CapturedRgbaFrame,
    current: &CapturedRgbaFrame,
    generation: u64,
    samples: &[CapturedRgbaFrame],
) -> Result<Vec<ContextFrame>, PlatformError> {
    let end = current.capture_ntp_ms;
    let start = prior
        .capture_ntp_ms
        .max(end.saturating_sub(MOTION_HORIZON_MS));
    let span = end.saturating_sub(start);
    let mut chosen: Vec<&CapturedRgbaFrame> = Vec::new();
    for (first_half, target) in [(true, start + span / 3), (false, end - span / 3)] {
        let best = samples
            .iter()
            .filter(|sample| {
                let t = sample.capture_ntp_ms;
                t > start
                    && t < end
                    && (t <= start + span / 2) == first_half
                    && (sample.display_id, sample.width, sample.height)
                        == (current.display_id, current.width, current.height)
                    && sample.rgba != current.rgba
                    && sample.rgba != prior.rgba
                    && !chosen.iter().any(|old| old.rgba == sample.rgba)
            })
            .min_by_key(|sample| sample.capture_ntp_ms.abs_diff(target));
        if let Some(sample) = best {
            chosen.push(sample);
        }
    }
    chosen
        .into_iter()
        .map(|sample| preview(sample, generation, false))
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) enum ObserveUntil {
    Refresh,
    Settled,
    Activation,
    IdleWait(Duration),
}

impl ObserveUntil {
    fn watch_activity(self, scope: &CaptureScope, config: &crate::ExecutorConfig) -> bool {
        config.watch_window_activity
            && matches!(self, Self::Settled | Self::Activation)
            && scope.button_window.is_none()
            && scope.policy.private_target_app.is_none()
            && !config.visual_control
    }

    fn passive_timing(
        self,
        budget: Duration,
        elapsed: Duration,
        forced: bool,
    ) -> Option<PassiveWaitTiming> {
        // The zero-duration path also serves as a tracking boundary, not a passive wait.
        if !matches!(self, Self::IdleWait(wait) if !wait.is_zero()) {
            return None;
        }
        Some(PassiveWaitTiming {
            budget_ms: u32::try_from(budget.as_millis()).unwrap_or(u32::MAX),
            observed_ms: u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX),
            trigger: if forced {
                PassiveWaitTrigger::Deadline
            } else {
                PassiveWaitTrigger::SettledChange
            },
            refreshed_after_stream: false,
        })
    }
}

pub(crate) fn sleep_budget(ms: u32) -> Duration {
    Duration::from_millis(u64::from(ms.min(350)))
}

pub(crate) struct Observation {
    worker: JoinSet<Result<Evidence, PlatformError>>,
    after: u64,
    pub changed: Arc<Notify>,
    pub generation: u64,
    pub started: Instant,
    scope: CaptureScope,
    watch_activity: bool,
}

impl Observation {
    pub fn start(
        scope: CaptureScope,
        reference: Option<CapturedRgbaFrame>,
        wakeup: Arc<Notify>,
        config: &crate::ExecutorConfig,
        until: ObserveUntil,
    ) -> Self {
        let started = Instant::now();
        let after = current_unix_ms().max(reference.as_ref().map_or(0, |f| f.capture_ntp_ms));
        let changed = Arc::new(Notify::new());
        let mut worker = JoinSet::new();
        let signal = changed.clone();
        let capture = scope.clone();
        let max_wait = Duration::from_millis(config.max_settle_wait_ms);
        let initial = Duration::from_millis(config.initial_settle_wait_ms);
        let poll = Duration::from_millis(config.settle_poll_interval_ms.max(1));
        let watch_activity = until.watch_activity(&scope, config);
        let deadline = match until {
            ObserveUntil::IdleWait(wait) => wait.max(poll).min(max_wait),
            ObserveUntil::Refresh | ObserveUntil::Settled | ObserveUntil::Activation => max_wait,
        };
        worker.spawn(async move {
            let mut detector = SettlementDetector::default();
            if let Some(frame) = reference.as_ref() {
                detector.push_rgba_frame(frame.width as usize, frame.height as usize, &frame.rgba);
            }
            let mut last = after;
            let mut motion = Vec::new();
            let mut saw_change = false;
            let mut activity = ActivityFence::start(&capture, watch_activity).await?;
            let mut interval = initial.min(poll);
            let mut tick = started;
            loop {
                let remaining = deadline.saturating_sub(started.elapsed());
                let delay = activity.delay(interval, tick);
                let _ = tokio::time::timeout(delay.min(remaining), wakeup.notified()).await;
                let forced = started.elapsed() >= deadline;
                tick = Instant::now();
                let Some(frame) = activity
                    .sample(&capture, watch_activity, &mut last, &mut detector, forced)
                    .await?
                else {
                    interval = poll;
                    continue;
                };
                let capture_ms = u32::try_from(tick.elapsed().as_millis()).unwrap_or(u32::MAX);
                let current = ObservedFrame::new(frame);
                let small = &current.thumbnail;
                let diff = detector.push_rgba_frame(
                    small.width as usize,
                    small.height as usize,
                    &small.rgba,
                );
                let novel = diff.novel_dirty_tiles > 0;
                if novel {
                    signal.notify_one();
                    saw_change = true;
                }
                if forced && !matches!(activity, ActivityFence::Unbound) && !diff.settled {
                    return Err(PlatformError::Capture(
                        "no stable frames after the window became idle".into(),
                    ));
                }
                if forced
                    || (diff.settled
                        && started.elapsed() >= initial
                        && (saw_change
                            || matches!(until, ObserveUntil::Settled | ObserveUntil::Refresh)))
                {
                    // Do not attach a duplicate of the final settled frame.
                    if motion
                        .last()
                        .is_some_and(|f: &CapturedRgbaFrame| f.rgba == small.rgba)
                    {
                        motion.pop();
                    }
                    return Ok(Evidence {
                        current,
                        motion,
                        track_motion: saw_change || matches!(until, ObserveUntil::IdleWait(_)),
                        capture_ms,
                        passive_wait: until.passive_timing(deadline, started.elapsed(), forced),
                        activity,
                    });
                }
                if novel {
                    remember_motion(&mut motion, current.thumbnail);
                    interval = poll;
                } else {
                    interval = (interval.max(poll) * 2).min(poll * 4);
                }
            }
        });
        Self {
            worker,
            after,
            changed,
            generation: scope.generation,
            started,
            scope,
            watch_activity,
        }
    }

    /// For a second, spatially separate drag, check the entire proposed stroke
    /// against a fresh sample taken after the first mouse-up.
    pub fn check_drag_path(
        &self,
        reference: &CapturedRgbaFrame,
        current: &CapturedRgbaFrame,
        from: Point,
        to: Point,
    ) -> Result<(), PlatformError> {
        let now = current_unix_ms();
        if current.capture_ntp_ms <= self.after
            || current.capture_ntp_ms > now
            || now - current.capture_ntp_ms > MAX_POINTER_AGE_MS
            || now.saturating_sub(reference.capture_ntp_ms) > MAX_TRACK_AGE_MS
        {
            return Err(PlatformError::StaleTarget);
        }
        let steps = u16::try_from(PREVIEW_EDGE).expect("thumbnail edge fits u16");
        for step in 0..=steps {
            let t = f32::from(step) / f32::from(steps);
            let point = Point::new(from.x + t * (to.x - from.x), from.y + t * (to.y - from.y));
            if target_changed(reference, current, point) {
                return Err(PlatformError::StaleTarget);
            }
        }
        Ok(())
    }

    pub async fn finish(mut self) -> Result<Evidence, PlatformError> {
        let mut observed = self
            .worker
            .join_next()
            .await
            .expect("one observation worker")
            .map_err(|err| PlatformError::Capture(format!("observation worker failed: {err}")))??;
        // The model may have kept generating long after we observed settlement.
        if current_unix_ms().saturating_sub(observed.current.full.capture_ntp_ms) > 150 {
            let started = Instant::now();
            let sample = self.scope.sample_window(true, self.watch_activity).await?;
            if observed.activity.hold(sample.activity)? {
                return Err(PlatformError::Capture(
                    "window still processing during post-stream refresh".into(),
                ));
            }
            observed.refresh(sample.frame)?;
            observed.capture_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        }
        Ok(observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_advances_both_images_but_keeps_only_distinct_motion() {
        let frame = |capture_ntp_ms, shade| CapturedRgbaFrame {
            display_id: 1,
            capture_ntp_ms,
            width: 640,
            height: 2,
            rgba: vec![shade; 640 * 2 * 4],
        };
        let mut evidence = Evidence {
            current: ObservedFrame::new(frame(10, 0)),
            motion: Vec::new(),
            track_motion: false,
            capture_ms: 0,
            passive_wait: None,
            activity: ActivityFence::default(),
        };
        let mut newer = frame(20, 0);
        newer.rgba[4] = 1; // Outside the thumbnail's sampling grid.
        evidence.refresh(newer).unwrap();
        assert_eq!(evidence.current.full.rgba[4], 1);
        assert_eq!(evidence.current.thumbnail.capture_ntp_ms, 20);
        assert!(evidence.motion.is_empty());
        assert!(!evidence.track_motion);

        assert!(evidence.refresh(frame(20, 42)).is_err());
        evidence.refresh(frame(30, 80)).unwrap();
        assert!(evidence.track_motion);
        assert_eq!(evidence.motion.len(), 1);
        assert_eq!(evidence.motion[0].capture_ntp_ms, 20);
        assert_eq!(evidence.motion[0].rgba[0], 0);
        assert_eq!(evidence.current.thumbnail.rgba[0], 80);
        assert_eq!(evidence.current.thumbnail.capture_ntp_ms, 30);
    }

    #[tokio::test]
    async fn a_late_sensor_read_cannot_trigger_a_catch_up_burst() {
        struct LateSensor(std::sync::Mutex<Option<tokio::time::Instant>>);

        impl ScreenCaptureProvider for LateSensor {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                std::thread::sleep(TRACK_POLL);
                *self.0.lock().unwrap() = Some(tokio::time::Instant::now());
                Ok(CapturedRgbaFrame {
                    display_id,
                    capture_ntp_ms: current_unix_ms(),
                    width: 32,
                    height: 32,
                    rgba: vec![0; 32 * 32 * 4],
                })
            }
        }

        let sensor = Arc::new(LateSensor(std::sync::Mutex::new(None)));
        let scope = CaptureScope {
            source: sensor.clone(),
            accessibility: None,
            policy: PrivacyMaskPolicy::default(),
            display_id: 0,
            display: None,
            generation: 1,
            motion_app: None,
            button_window: None,
        };
        let reference = CapturedRgbaFrame {
            display_id: 0,
            capture_ntp_ms: current_unix_ms(),
            width: 32,
            height: 32,
            rgba: vec![0; 32 * 32 * 4],
        };
        let mut window = MotionWindow::new(scope, &reference, true);
        window.next = tokio::time::Instant::now();
        window
            .sample(&DisplayFrameFence::default(), &AtomicBool::new(false))
            .await
            .unwrap();
        let captured = sensor.0.lock().unwrap().unwrap();
        // Sensor timestamps are integral milliseconds.
        assert!(window.next + Duration::from_millis(1) >= captured + TRACK_POLL);
    }

    #[test]
    fn motion_uses_distinct_time_slices_not_the_last_two_polls() {
        let frame = |capture_ntp_ms, shade| CapturedRgbaFrame {
            display_id: 1,
            capture_ntp_ms,
            width: 8,
            height: 8,
            rgba: vec![shade; 8 * 8 * 4],
        };
        let prior = frame(100, 0);
        let current = frame(6_000, 255);
        let samples = [
            frame(2_999, 1),
            frame(4_000, 0),
            frame(4_030, 2),
            frame(4_999, 2),
            frame(5_000, 255),
            CapturedRgbaFrame {
                display_id: 2,
                ..frame(5_000, 3)
            },
            frame(5_100, 4),
            frame(5_960, 5),
            frame(5_990, 6),
            frame(6_001, 7),
        ];
        let selected = motion_previews(&prior, &current, 8, &samples).unwrap();
        assert_eq!(
            selected
                .iter()
                .map(|s| s.frame.capture_ntp_ms)
                .collect::<Vec<_>>(),
            [4_030, 5_100],
        );
        assert!(selected.iter().all(|s| s.frame.frame_generation == 8));
    }
}
