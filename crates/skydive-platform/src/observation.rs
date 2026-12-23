//! Task-scoped, post-input observation. No screen history is written to disk.

use std::sync::Arc;
use std::time::{Duration, Instant};

use skydive_proto::{ContextFrame, MAX_CONTEXT_FRAMES, Point};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use crate::capture::{
    CapturedRgbaFrame, build_screen_frame_payload, current_unix_ms, downscale_rgba_if_needed,
};
use crate::coordinates::DisplayInfo;
use crate::secure_mask::{
    FramePrivacyVerdict, PrivacyMaskPolicy, apply_privacy_masks_rgba, evaluate_frame_privacy,
};
use crate::settlement::SettlementDetector;
use crate::traits::{AccessibilityProvider, PlatformError, ScreenCaptureProvider};

const PREVIEW_EDGE: u32 = 320;
const PULL_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub(crate) struct CaptureScope {
    pub source: Arc<dyn ScreenCaptureProvider>,
    pub accessibility: Option<Arc<dyn AccessibilityProvider>>,
    pub policy: PrivacyMaskPolicy,
    pub display_id: u16,
    pub display: Option<DisplayInfo>,
    pub generation: u64,
}

impl CaptureScope {
    pub fn read(&self, fresh: bool) -> Result<CapturedRgbaFrame, PlatformError> {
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
        match evaluate_frame_privacy(&self.policy, self.accessibility.as_deref()) {
            FramePrivacyVerdict::Hold(reason) => {
                Err(PlatformError::Capture(reason.overlay_message()))
            }
            FramePrivacyVerdict::Allow {
                mask_rects,
                private_keep_rect,
            } => {
                apply_privacy_masks_rgba(&mut frame, self.display, &mask_rects, private_keep_rect);
                Ok(frame)
            }
        }
    }

    pub async fn sample(&self, fresh: bool) -> Result<CapturedRgbaFrame, PlatformError> {
        let scope = self.clone();
        tokio::time::timeout(
            PULL_TIMEOUT,
            tokio::task::spawn_blocking(move || scope.read(fresh)),
        )
        .await
        .map_err(|_| PlatformError::Capture("observation capture timed out".into()))?
        .map_err(|err| PlatformError::Capture(format!("capture worker failed: {err}")))?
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

/// Compare a small neighborhood rather than rejecting a click for an unrelated ticker.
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
    let mut changed = 0;
    let mut count = 0;
    for row in y.saturating_sub(3)..=(y + 3).min(before.height - 1) {
        for col in x.saturating_sub(3)..=(x + 3).min(before.width - 1) {
            let offset = (row as usize * before.width as usize + col as usize) * 4;
            if (offset..offset + 3).any(|i| before.rgba[i].abs_diff(after.rgba[i]) > 32) {
                // A small target can occupy only the center pixel after downscaling.
                if col == x && row == y {
                    return true;
                }
                changed += 1;
            }
            count += 1;
        }
    }
    changed * 4 >= count
}

pub(crate) struct Evidence {
    pub current: CapturedRgbaFrame,
    pub motion: Vec<ContextFrame>,
    pub capture_ms: u32,
}

#[derive(Clone, Copy)]
pub(crate) enum ObserveUntil {
    Settled,
    Activation,
    IdleWait(Duration),
}

pub(crate) fn sleep_budget(ms: u32) -> Duration {
    Duration::from_millis(u64::from(ms.min(350)))
}

pub(crate) struct Observation {
    worker: JoinSet<Result<Evidence, PlatformError>>,
    pub changed: Arc<Notify>,
    pub generation: u64,
    pub started: Instant,
    scope: CaptureScope,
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
        let deadline = match until {
            ObserveUntil::IdleWait(wait) => wait.max(poll).min(max_wait),
            ObserveUntil::Settled | ObserveUntil::Activation => max_wait,
        };
        worker.spawn(async move {
            let mut detector = SettlementDetector::default();
            if let Some(frame) = reference.as_ref() {
                detector.push_rgba_frame(frame.width as usize, frame.height as usize, &frame.rgba);
            }
            let mut last = after;
            let mut motion = Vec::new();
            let mut saw_change = false;
            let mut delay = initial.min(poll);
            loop {
                let remaining = deadline.saturating_sub(started.elapsed());
                let _ = tokio::time::timeout(delay.min(remaining), wakeup.notified()).await;
                let forced = started.elapsed() >= deadline;
                let read_start = Instant::now();
                let frame = capture.sample(forced).await?;
                let capture_ms =
                    u32::try_from(read_start.elapsed().as_millis()).unwrap_or(u32::MAX);
                if frame.capture_ntp_ms <= last {
                    if forced {
                        return Err(PlatformError::Capture(
                            "no fresh frame after input; refusing to reuse a cached observation"
                                .into(),
                        ));
                    }
                    delay = poll;
                    continue;
                }
                last = frame.capture_ntp_ms;
                let small = thumbnail(&frame);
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
                if forced
                    || (diff.settled
                        && started.elapsed() >= initial
                        && (saw_change || matches!(until, ObserveUntil::Settled)))
                {
                    // Do not attach a duplicate of the final settled frame.
                    if motion
                        .last()
                        .is_some_and(|f: &CapturedRgbaFrame| f.rgba == small.rgba)
                    {
                        motion.pop();
                    }
                    return Ok(Evidence {
                        current: frame,
                        motion: motion
                            .iter()
                            .map(|f| preview(f, capture.generation, false))
                            .collect::<Result<_, _>>()?,
                        capture_ms,
                    });
                }
                if novel {
                    if motion.len() == MAX_CONTEXT_FRAMES - 1 {
                        motion.remove(0);
                    }
                    motion.push(small);
                    delay = poll;
                } else {
                    delay = (delay.max(poll) * 2).min(poll * 4);
                }
            }
        });
        Self {
            worker,
            changed,
            generation: scope.generation,
            started,
            scope,
        }
    }

    pub async fn finish(mut self) -> Result<Evidence, PlatformError> {
        let mut observed = self
            .worker
            .join_next()
            .await
            .expect("one observation worker")
            .map_err(|err| PlatformError::Capture(format!("observation worker failed: {err}")))??;
        // The model may have kept generating long after we observed settlement.
        if current_unix_ms().saturating_sub(observed.current.capture_ntp_ms) > 150 {
            let started = Instant::now();
            let latest = self.scope.sample(true).await?;
            if latest.capture_ntp_ms <= observed.current.capture_ntp_ms {
                return Err(PlatformError::Capture(
                    "post-stream frame was not refreshed".into(),
                ));
            }
            let old = thumbnail(&observed.current);
            if old.rgba != thumbnail(&latest).rgba {
                if observed.motion.len() >= MAX_CONTEXT_FRAMES - 1 {
                    observed.motion.remove(0);
                }
                observed.motion.push(preview(&old, self.generation, false)?);
            }
            observed.capture_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            observed.current = latest;
        }
        Ok(observed)
    }
}
